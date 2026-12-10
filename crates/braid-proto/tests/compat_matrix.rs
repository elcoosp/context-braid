//! M23 — Cross-component version handshake and compatibility matrix
//! (`docs/milestones/M23.md`): the pure compatibility engine shipped in
//! `braid-proto` so the daemon *and* every client evaluate skew the same way.
//!
//! Milestone acceptance criterion pinned here (quote for plan-fidelity):
//! - **M23 A1** — "A v0.2.0 Raycast against a new daemon works via the shim;
//!   a new Raycast against an old daemon shows an actionable message."
//!   The first half is the daemon side (the v1 shim keeps serving old
//!   clients — pinned by the M7 A3 conformance test); the second half is the
//!   client side: a client evaluating an old daemon through this engine gets
//!   `upgrade_daemon` with an actionable reason the UI renders as the
//!   "Update X" call-to-action (M23 T3).
//!
//! T2 pins: `schema/compat.json` is the shipped matrix; the CI-side tests
//! here verify it covers the previous two minor releases per component.

use braid_proto::v2::{
    CompatMatrix, CompatibilityStatus, ComponentCompat, EvaluatorIdentity, PeerIdentity,
    evaluate_compatibility,
};

/// Matrix release `0.2.0`: every component is supported back to `0.2.0`
/// (there are no previous minors to cover yet — the T2 "previous two minor
/// releases" window starts empty at the first release carrying the matrix).
fn release_020_matrix() -> CompatMatrix {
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
                max: None,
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

fn daemon_evaluator(release: &str) -> EvaluatorIdentity {
    EvaluatorIdentity {
        component: "daemon".to_string(),
        version: release.to_string(),
        protocol_majors: vec!["v1".to_string(), "v2".to_string()],
    }
}

/// M23 T1: a current-line client inside the supported window is `ok`.
#[test]
fn current_raycast_against_current_daemon_is_ok() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "raycast".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: Some("v2".to_string()),
            protocol_max: Some("v2".to_string()),
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::Ok);
    assert!(
        verdict.degraded_features.is_empty(),
        "an in-window client loses no features"
    );
}

/// M23 A1 (second half), client side: a *new* Raycast evaluating an *old*
/// daemon gets `upgrade_daemon` with an actionable reason — the raw material
/// of the T3 "Update the daemon" call-to-action.
#[test]
fn new_raycast_against_old_daemon_is_upgrade_daemon_with_actionable_reason() {
    // The 0.3.0 Raycast ships a matrix whose daemon window starts at its
    // own release: it requires a daemon from 0.3.0 on.
    let mut raycast_030_matrix = CompatMatrix {
        release: "0.3.0".to_string(),
        ..release_020_matrix()
    };
    for entry in &mut raycast_030_matrix.compat {
        if entry.component == "daemon" {
            entry.min = "0.3.0".to_string();
        }
    }
    let verdict = evaluate_compatibility(
        &EvaluatorIdentity {
            component: "raycast".to_string(),
            version: "0.3.0".to_string(),
            protocol_majors: vec!["v2".to_string()],
        },
        &PeerIdentity {
            component: "daemon".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: None,
            protocol_max: None,
        },
        &raycast_030_matrix,
    );
    assert_eq!(verdict.status, CompatibilityStatus::UpgradeDaemon);
    assert!(
        verdict.reason.contains("0.2.0") && verdict.reason.contains("0.3.0"),
        "the reason names both versions so the user can act: {}",
        verdict.reason
    );
}

/// M23 T1: a client below the matrix window is told to upgrade itself.
#[test]
fn too_old_client_is_upgrade_client() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "extension".to_string(),
            version: Some("0.1.0".to_string()),
            protocol_min: None,
            protocol_max: None,
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::UpgradeClient);
    assert!(
        verdict.reason.contains("extension"),
        "the reason names the component to update: {}",
        verdict.reason
    );
}

/// M23 T1: a client newer than the evaluator's tested ceiling (`max`) is
/// told the evaluator side must move — from the daemon's perspective that is
/// `upgrade_daemon`'s mirror: the *client* is too new for this daemon.
#[test]
fn too_new_client_against_capped_matrix_is_upgrade_daemon() {
    let mut matrix = release_020_matrix();
    for entry in &mut matrix.compat {
        if entry.component == "extension" {
            entry.max = Some("0.2.0".to_string());
        }
    }
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "extension".to_string(),
            version: Some("9.9.9".to_string()),
            protocol_min: None,
            protocol_max: None,
        },
        &matrix,
    );
    assert_eq!(verdict.status, CompatibilityStatus::UpgradeDaemon);
}

/// M23 T1 `degraded(features)`: a peer that tops out at `v1` cannot carry
/// the v2-only features (M8 subscriptions, M54 ASP) — they are named, the
/// session itself still serves on the shim surface.
#[test]
fn v1_capped_peer_is_degraded_with_named_features() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "raycast".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: Some("v1".to_string()),
            protocol_max: Some("v1".to_string()),
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::Degraded);
    assert!(
        verdict
            .degraded_features
            .contains(&"dashboard.subscription".to_string()),
        "subscriptions are v2-only (M8): {:?}",
        verdict.degraded_features
    );
    assert!(
        verdict.degraded_features.contains(&"asp.v1".to_string()),
        "ASP is v2-only (M54): {:?}",
        verdict.degraded_features
    );
}

/// M23 T1: a peer whose declared protocol floor is above anything the
/// evaluator serves cannot talk at all — the engine flags it so the
/// transport answers `E2004` (the pre-M23 behaviour for a client that does
/// not accept v2).
#[test]
fn peer_requiring_newer_major_than_evaluator_serves_is_upgrade_daemon() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "cli".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: Some("v3".to_string()),
            protocol_max: Some("v3".to_string()),
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::UpgradeDaemon);
    assert!(
        verdict.reason.contains("v3"),
        "the reason names the required protocol major: {}",
        verdict.reason
    );
}

/// M23 A1 (first half, engine side): a pre-M23 client that declares no
/// identity at all gets no compatibility pressure — the verdict is `ok` with
/// an explanatory reason, never a refusal (the shim keeps working).
#[test]
fn identity_free_client_is_ok_with_explanatory_reason() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "raycast".to_string(),
            version: None,
            protocol_min: None,
            protocol_max: None,
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::Ok);
    assert!(
        !verdict.reason.is_empty(),
        "the reason explains why no verdict pressure applies"
    );
}

/// Unknown components are served liberally (never locked out of a working
/// connection by a matrix gap) — `ok` with a reason.
#[test]
fn unknown_component_is_ok() {
    let verdict = evaluate_compatibility(
        &daemon_evaluator("0.2.0"),
        &PeerIdentity {
            component: "future-thing".to_string(),
            version: Some("1.0.0".to_string()),
            protocol_min: Some("v2".to_string()),
            protocol_max: Some("v2".to_string()),
        },
        &release_020_matrix(),
    );
    assert_eq!(verdict.status, CompatibilityStatus::Ok);
}

/// M23 T2: the shipped `schema/compat.json` parses into the engine's matrix,
/// carries the daemon entry plus every role component, and its support
/// windows stay inside the "previous two minor releases" rule.
#[test]
fn embedded_compat_matrix_is_complete_and_windowed() {
    let matrix = CompatMatrix::embedded();
    assert_eq!(matrix.schema, 1, "matrix schema version");
    assert!(
        matrix.compat.iter().any(|c| c.component == "daemon"),
        "the matrix must cover the daemon itself (client-side evaluation)"
    );
    for component in ["extension", "host", "raycast", "cli", "app", "plugin"] {
        assert!(
            matrix.compat.iter().any(|c| c.component == component),
            "component '{component}' missing from schema/compat.json"
        );
    }
    // T2: "tested in CI against the previous two minor releases" — each min
    // sits inside the two-minor window below the release it ships with.
    let release = parse_version(&matrix.release);
    for entry in &matrix.compat {
        let min = parse_version(&entry.min);
        assert!(
            min <= release,
            "{}.min {} is newer than the release {} it ships with",
            entry.component,
            entry.min,
            matrix.release
        );
        let two_minors_back = (release.1.saturating_sub(2), release.0);
        assert!(
            (min.1, min.0) >= two_minors_back,
            "{}.min {} falls outside the previous-two-minor window of {}",
            entry.component,
            entry.min,
            matrix.release
        );
    }
    assert!(
        matrix.protocol_majors.iter().any(|m| m == "v2"),
        "the current line serves protocol v2"
    );
}

/// `(major, minor, patch)` tuple for the window arithmetic.
fn parse_version(raw: &str) -> (u64, u64, u64) {
    let mut parts = raw.split('.');
    let major = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .unwrap_or(0);
    (major, minor, patch)
}
