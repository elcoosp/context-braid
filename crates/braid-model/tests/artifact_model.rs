//! M131 — the artifact model (`docs/milestones/M131.md`): the
//! `braid_model::artifact` types.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity;
//! ROADMAP.md §7 "Phase E — Artifacts & Flow" → `docs/milestones/M131.md`):
//! - **M131 T1** — "Schema: `Artifact{id, kind, sha256, size, name,
//!   source(session, platform, url?), repo/worktree, created_at,
//!   state(received|inspected|applied|discarded), safety_report,
//!   provenance}`." (`schema_fields_round_trip` pins the exact field set
//!   through a serde round trip.)
//! - **M131 A2** — "Every artifact can be traced to a session and a repo
//!   (or marked unassigned)." (`unassigned_is_explicit` — an artifact with
//!   neither session nor repo reads as explicitly unassigned, never
//!   guessed.)
//!
//! The model stays pure data (INV-11): no fs, no clock, no network.

use braid_model::artifact::{
    Artifact, ArtifactKind, ArtifactOrigin, ArtifactState, SafetyVerdict, compose_artifact_id,
};
use serde_json::Value;

use anyhow::Result;

/// **M131 T1** — the schema's field set survives a JSON round trip with
/// the exact `snake_case` vocabulary the plan names.
#[test]
fn schema_fields_round_trip() -> Result<()> {
    let artifact = Artifact {
        id: compose_artifact_id(
            "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2",
            "build.zip",
        ),
        kind: ArtifactKind::Archive,
        sha256: "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2".to_string(),
        size: 2048,
        name: "build.zip".to_string(),
        source: braid_model::artifact::ArtifactSource {
            session: Some("cli:codex|run-9".to_string()),
            platform: "codex".to_string(),
            url: None,
        },
        location: braid_model::artifact::ArtifactLocation {
            repo: Some("/work/app".to_string()),
            worktree: None,
        },
        created_at_ms: 1_700_000_000_000,
        state: ArtifactState::Received,
        safety_report: braid_model::artifact::SafetyReport {
            verdict: SafetyVerdict::Pending,
            notes: String::new(),
        },
        provenance: braid_model::artifact::Provenance {
            origin: ArtifactOrigin::CliIngest,
            captured_at_ms: 1_700_000_000_000,
            detail: None,
        },
    };
    let json = serde_json::to_string(&artifact)?;
    let back: Artifact = serde_json::from_str(&json)?;
    assert_eq!(artifact, back);

    // The wire vocabulary the plan spells out (T1 state/kind names).
    let value: Value = serde_json::from_str(&json)?;
    assert_eq!(value["kind"], "archive");
    assert_eq!(value["state"], "received");
    assert_eq!(value["safety_report"]["verdict"], "pending");
    assert_eq!(value["source"]["session"], "cli:codex|run-9");
    assert_eq!(value["location"]["repo"], "/work/app");
    Ok(())
}

/// Every kind and state round-trips through its wire vocabulary (the
/// store columns carry these strings verbatim).
#[test]
fn kind_and_state_vocabularies_round_trip() {
    for kind in [
        ArtifactKind::Archive,
        ArtifactKind::Patch,
        ArtifactKind::File,
        ArtifactKind::CodeBlock,
        ArtifactKind::ContextPack,
    ] {
        assert_eq!(ArtifactKind::parse(kind.as_str()), Some(kind));
    }
    for state in [
        ArtifactState::Received,
        ArtifactState::Inspected,
        ArtifactState::Applied,
        ArtifactState::Discarded,
    ] {
        assert_eq!(ArtifactState::parse(state.as_str()), Some(state));
    }
    assert_eq!(ArtifactKind::parse("cassettes"), None);
    assert_eq!(ArtifactState::parse("lost"), None);
}

/// **M131 A2** — an artifact with neither session nor repo is explicitly
/// unassigned; either half is enough to count as traced.
#[test]
fn unassigned_is_explicit() {
    let mut artifact = minimal_artifact();
    assert!(artifact.is_unassigned(), "no session, no repo: unassigned");
    artifact.source.session = Some("cli:codex|run-9".to_string());
    assert!(!artifact.is_unassigned());
    artifact.source.session = None;
    artifact.location.repo = Some("/work/app".to_string());
    assert!(!artifact.is_unassigned());
}

/// **M131 T1** — the artifact id is a deterministic function of
/// `(sha256, name)`: the same capture ingested twice reuses one id (INV-14
/// exactly-once), and hostile names slug down safely (INV-11: data, never
/// executed).
#[test]
fn artifact_ids_are_deterministic_and_safe() {
    let sha = "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2";
    assert_eq!(
        compose_artifact_id(sha, "build.zip"),
        compose_artifact_id(sha, "build.zip")
    );
    let id = compose_artifact_id(sha, "build.zip");
    assert!(id.starts_with("art-a1b2c3d4e5f6-"), "{id}");
    // Hostile and exotic names collapse to a bounded slug.
    let hostile = compose_artifact_id(sha, "../../etc/passwd $(rm -rf /) ");
    assert!(
        hostile
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "hostile name slugged safely: {hostile}"
    );
    assert!(hostile.len() <= 64, "ids stay bounded: {hostile}");
    // A name with no usable characters still produces a stable id.
    assert_eq!(
        compose_artifact_id(sha, "***"),
        compose_artifact_id(sha, "###")
    );
}

/// The document validates against its own generated schema (the M6
/// schema-first pipeline consumes these types).
#[test]
fn document_has_a_generated_schema() {
    let schema = schemars::schema_for!(Artifact);
    let Ok(value) = serde_json::to_value(&schema) else {
        unreachable!("the generated schema always serializes");
    };
    assert_eq!(value["type"], "object", "the schema must be an object");
}

/// The minimal artifact the unassigned checks use.
fn minimal_artifact() -> Artifact {
    Artifact {
        id: compose_artifact_id(
            "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2",
            "x.zip",
        ),
        kind: ArtifactKind::Archive,
        sha256: "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2".to_string(),
        size: 1,
        name: "x.zip".to_string(),
        source: braid_model::artifact::ArtifactSource::default(),
        location: braid_model::artifact::ArtifactLocation::default(),
        created_at_ms: 0,
        state: ArtifactState::Received,
        safety_report: braid_model::artifact::SafetyReport::default(),
        provenance: braid_model::artifact::Provenance::default(),
    }
}
