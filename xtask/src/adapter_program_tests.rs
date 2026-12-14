//! M205 acceptance tests (`docs/milestones/M205.md`) — the community
//! adapter program.
//!
//! The first test in each group encodes the plan's acceptance criterion
//! so a reviewer can verify plan-fidelity against the quoted roadmap
//! line:
//!
//! > **A1.** A community PR adding an adapter is validated fully by
//! > automation without maintainer manual testing.
//! > **A2.** Adapter health dashboard updates nightly.
//!
//! and the scope they pin:
//!
//! > **T1.** Contribution pipeline: fixture requirements, conformance
//! > suite, health canaries, performance budget checks, PR bots with
//! > pass/fail reports; CODEOWNERS per adapter; maintainer rotation.
//! > **T2.** Recognition and ownership metadata; deprecation policy for
//! > abandoned adapters.
//! > **T3.** Public dashboard of adapter health.
//!
//! Everything runs on synthetic fixture trees (tempdirs) so the
//! validator is exercised exactly as the CI job and the nightly
//! dashboard refresh exercise it: pure path-in, findings/dashboard-out.

use std::path::Path;

use crate::adapter_program::{
    AdapterFinding, MAX_MANIFEST_BYTES, Severity, dashboard_is_stale, render_dashboard,
    render_report, validate_adapter_set,
};

/// A complete adapter manifest (`serde_json` keeps the fixtures
/// whitespace-independent).
fn adapter_body(
    id: &str,
    health_checks: &serde_json::Value,
    ownership: Option<serde_json::Value>,
    deprecated: Option<serde_json::Value>,
) -> String {
    let mut body = serde_json::json!({
        "format": "context-braid/adapter",
        "formatVersion": 1,
        "id": id,
        "name": id,
        "urls": [{ "match": format!("https://{id}.example.org/*"), "pathRules": ["^/chat/"] }],
        "capabilities": ["dom-state"],
        "signals": [],
        "artifacts": {},
        "health": { "checks": health_checks },
        "i18n": {},
    });
    let object = body.as_object_mut().expect("an object");
    if let Some(ownership) = ownership {
        object.insert("ownership".to_string(), ownership);
    }
    if let Some(deprecated) = deprecated {
        object.insert("deprecated".to_string(), deprecated);
    }
    body.to_string()
}

fn full_ownership() -> serde_json::Value {
    serde_json::json!({ "maintainer": "@elcoosp", "since": "0.2.0" })
}

fn one_canary() -> serde_json::Value {
    serde_json::json!([
        { "id": "anchor", "selector": "[data-test]", "expect": "present", "description": "anchor still renders" }
    ])
}

/// Writes `*.adapter.json` files, a fixtures manifest and a CODEOWNERS
/// file into a synthetic repo slice; returns the three paths.
fn synthetic_repo(
    dir: &Path,
    fixture_platforms: &[&str],
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let adapters_dir = dir.join("adapters");
    std::fs::create_dir_all(&adapters_dir).expect("mkdir");
    let mut platforms = String::new();
    for (index, id) in fixture_platforms.iter().enumerate() {
        let states = (0..5)
            .map(|s| format!(r#""state{s}": {{}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let comma = if index + 1 < fixture_platforms.len() {
            ","
        } else {
            ""
        };
        platforms.push_str(&format!(r#""{id}": {{ "states": {{{states}}} }}{comma}"#));
    }
    let fixtures_manifest = dir.join("fixtures-manifest.json");
    std::fs::write(
        &fixtures_manifest,
        format!(r#"{{ "versionDate": "2026-12-06", "platforms": {{{platforms}}} }}"#),
    )
    .expect("write fixtures manifest");
    let codeowners = dir.join("CODEOWNERS");
    std::fs::write(&codeowners, "* @elcoosp\n").expect("write codeowners");
    (adapters_dir, fixtures_manifest, codeowners)
}

/// Places real adapter bodies over the placeholder writes (the manifest
/// fixture above pins the fixture states per id).
fn write_bodies(dir: &Path, adapters: &[(&str, String)]) -> std::path::PathBuf {
    let adapters_dir = dir.join("adapters");
    for (id, body) in adapters {
        std::fs::write(adapters_dir.join(format!("{id}.adapter.json")), body).expect("write body");
    }
    adapters_dir
}

// ---------------------------------------------------------------------------
// A1 — the automated contribution pipeline.
// ---------------------------------------------------------------------------

/// A1 (quoted above): a community PR adding an adapter is validated
/// fully by automation — a complete adapter (fixtures, canary, ownership
/// metadata, within budgets) passes with zero error findings.
#[test]
fn a1_complete_community_adapter_passes_automation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, owners) = synthetic_repo(dir.path(), &["new-agent"]);
    let adapters = write_bodies(
        dir.path(),
        &[(
            "new-agent",
            adapter_body("new-agent", &one_canary(), Some(full_ownership()), None),
        )],
    );
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    let errors: Vec<&AdapterFinding> = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "a complete adapter passes: {errors:?}");
}

/// A1: the same adapter missing its fixture corpus, its health canary
/// and its ownership metadata fails with all three reasons named — the
/// automation, not a maintainer, catches the incomplete PR.
#[test]
fn a1_incomplete_adapter_fails_with_named_reasons() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, owners) = synthetic_repo(dir.path(), &[]);
    let adapters = write_bodies(
        dir.path(),
        &[(
            "half-baked",
            adapter_body("half-baked", &serde_json::json!([]), None, None),
        )],
    );
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    let messages: Vec<String> = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .map(|f| format!("{}: {}", f.adapter, f.message))
        .collect();
    assert!(
        messages.iter().any(|m| m.contains("fixture")),
        "missing fixture corpus is named: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("canary")),
        "missing health canary is named: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("ownership")),
        "missing ownership metadata is named: {messages:?}"
    );
}

/// T1 (quoted above): the pass/fail report renders one line per finding
/// with the adapter named — the artifact the PR bot posts.
#[test]
fn t1_report_names_every_finding_and_the_verdict() {
    let findings = vec![AdapterFinding {
        adapter: "half-baked".to_string(),
        severity: Severity::Error,
        message: "fixture corpus missing: need >= 5 states".to_string(),
    }];
    let report = render_report(&findings, 1);
    assert!(report.contains("half-baked"), "finding named: {report}");
    assert!(report.contains("FAIL"), "verdict rendered: {report}");
    let report = render_report(&[], 2);
    assert!(report.contains("PASS"), "clean verdict rendered: {report}");
    assert!(report.contains('2'), "adapter count rendered: {report}");
}

/// T1 (quoted above): performance budget checks — a manifest over the
/// byte budget fails the pipeline before any review time is spent.
#[test]
fn t1_manifest_over_the_byte_budget_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, owners) = synthetic_repo(dir.path(), &["huge"]);
    let mut body = adapter_body("huge", &one_canary(), Some(full_ownership()), None);
    while body.len() <= MAX_MANIFEST_BYTES {
        body = body.replace(
            "\"signals\":[],",
            "\"signals\":[],\"padding\":\"0123456789\",",
        );
    }
    let adapters = write_bodies(dir.path(), &[("huge", body)]);
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    assert!(
        findings
            .iter()
            .any(|f| f.adapter == "huge" && f.message.contains("budget")),
        "the byte budget is enforced: {findings:?}"
    );
}

/// T1 (quoted above): CODEOWNERS coverage — every adapter file path is
/// matched by at least one ownership rule, so a new adapter is always
/// review-routable.
#[test]
fn t1_every_adapter_path_is_covered_by_codeowners() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, _owners) = synthetic_repo(dir.path(), &["owned"]);
    let adapters = write_bodies(
        dir.path(),
        &[(
            "owned",
            adapter_body("owned", &one_canary(), Some(full_ownership()), None),
        )],
    );

    // An empty CODEOWNERS file leaves the adapter unroutable: an error.
    let bare = dir.path().join("CODEOWNERS-bare");
    std::fs::write(&bare, "# no rules yet\n").expect("write");
    let findings = validate_adapter_set(&adapters, &fixtures, &bare).expect("gate inputs readable");
    assert!(
        findings
            .iter()
            .any(|f| f.adapter == "owned" && f.message.contains("CODEOWNERS")),
        "uncovered adapter is named: {findings:?}"
    );

    // The default rule covers it.
    let owners = dir.path().join("CODEOWNERS");
    std::fs::write(&owners, "* @elcoosp\n").expect("write");
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    assert!(
        !findings.iter().any(|f| f.message.contains("CODEOWNERS")),
        "the default rule covers the adapter: {findings:?}"
    );
}

// ---------------------------------------------------------------------------
// T2 — ownership metadata and the deprecation policy.
// ---------------------------------------------------------------------------

/// T2 (quoted above): the deprecation policy is validated — a deprecated
/// adapter must carry `since`, a non-empty `reason`, and a `successor`
/// that names a different, existing adapter.
#[test]
fn t2_deprecation_policy_is_validated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, owners) = synthetic_repo(dir.path(), &["old-agent", "new-agent"]);
    let adapters = write_bodies(
        dir.path(),
        &[
            (
                "new-agent",
                adapter_body("new-agent", &one_canary(), Some(full_ownership()), None),
            ),
            (
                "old-agent",
                adapter_body(
                    "old-agent",
                    &one_canary(),
                    Some(full_ownership()),
                    Some(serde_json::json!({
                        "since": "0.3.0",
                        "reason": "vendor shut the product down",
                        "successor": "new-agent"
                    })),
                ),
            ),
        ],
    );
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    assert!(
        !findings
            .iter()
            .filter(|f| f.adapter == "old-agent")
            .any(|f| f.severity == Severity::Error),
        "a well-formed deprecation passes: {findings:?}"
    );

    // A successor that does not exist is an error.
    let bogus = adapter_body(
        "old-agent",
        &one_canary(),
        Some(full_ownership()),
        Some(serde_json::json!({
            "since": "0.3.0",
            "reason": "vendor shut the product down",
            "successor": "ghost-agent"
        })),
    );
    std::fs::write(adapters.join("old-agent.adapter.json"), bogus).expect("write");
    let findings =
        validate_adapter_set(&adapters, &fixtures, &owners).expect("gate inputs readable");
    assert!(
        findings
            .iter()
            .any(|f| f.adapter == "old-agent" && f.message.contains("successor")),
        "an unknown successor is rejected: {findings:?}"
    );
}

// ---------------------------------------------------------------------------
// T3 — the public health dashboard.
// ---------------------------------------------------------------------------

/// T3 (quoted above): the dashboard renders one row per adapter with
/// owner, deprecation status and the health canary count, and is
/// deterministic (the `--check` drift gate compares the regenerated
/// dashboard byte-for-byte).
#[test]
fn t3_dashboard_rows_are_deterministic_and_complete() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_adapters, fixtures, owners) = synthetic_repo(dir.path(), &["alpha", "beta"]);
    let adapters = write_bodies(
        dir.path(),
        &[
            (
                "alpha",
                adapter_body("alpha", &one_canary(), Some(full_ownership()), None),
            ),
            (
                "beta",
                adapter_body(
                    "beta",
                    &one_canary(),
                    Some(full_ownership()),
                    Some(serde_json::json!({
                        "since": "0.3.0",
                        "reason": "vendor shut the product down"
                    })),
                ),
            ),
        ],
    );

    let first = render_dashboard(&adapters, &fixtures, &owners);
    let second = render_dashboard(&adapters, &fixtures, &owners);
    assert_eq!(first, second, "the dashboard is deterministic");

    for id in ["alpha", "beta"] {
        assert!(first.contains(id), "row for {id}: {first}");
    }
    assert!(first.contains("@elcoosp"), "owners shown: {first}");
    assert!(
        first.contains("deprecated"),
        "deprecation surfaced: {first}"
    );

    // The staleness check drives the nightly refresh (A2): an empty
    // dashboard file is stale; the freshly rendered content is not.
    let out = dir.path().join("health.md");
    std::fs::write(&out, "").expect("write");
    assert!(dashboard_is_stale(&out, &first), "empty file is stale");
    std::fs::write(&out, &first).expect("write");
    assert!(!dashboard_is_stale(&out, &first), "fresh file is not stale");
}
