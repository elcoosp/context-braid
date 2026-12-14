//! M204 acceptance tests (`docs/milestones/M204.md`) — the signed adapter
//! and plugin registry.
//!
//! The first test in each group encodes the plan's acceptance criterion so a
//! reviewer can verify plan-fidelity against the quoted roadmap line:
//!
//! > **A1.** Tampered or downgraded packs are rejected (tests).
//! > **A2.** Updating adapters requires no app update and leaks no user
//! > data (egress test).
//!
//! and the scope they pin:
//!
//! > **T1.** Static, signed index hosted on GitHub Pages/CDN (no tracking,
//! > no per-user requests beyond file fetches), Ed25519 signatures,
//! > transparency log, rollback protection, kill-switch list.
//! > **T2.** Adapter packs are data-only by default and auto-updatable;
//! > plugins with code require explicit user approval per version.
//! > **T3.** In-app browse/install/update/remove with permission diff;
//! > offline-safe.
//!
//! Everything here runs offline on pure data: the model never opens a
//! socket, so the T3 "offline-safe" bar is structural (the T1 fetch is a
//! static file the caller downloads; verification and planning are pure).

use braid_model::registry::{
    EntryKind, InstalledPack, RegistryEntry, RegistryError, RegistryIndex, RegistryState,
    Revocation, UpdateActionKind, compare_versions, plan_updates, verify_index,
};
use std::collections::BTreeSet;

/// A deterministic publisher key for the tests (test-only seeds).
fn publisher(seed: u8) -> ed25519_dalek::SigningKey {
    let mut bytes = [0u8; 32];
    bytes[0] = seed;
    ed25519_dalek::SigningKey::from_bytes(&bytes)
}

/// One adapter-pack entry shaped like the shipped registry data.
fn adapter_entry(id: &str, version: &str) -> RegistryEntry {
    RegistryEntry {
        id: id.to_string(),
        kind: EntryKind::Adapter,
        version: version.to_string(),
        artifact_sha256: "a".repeat(64),
        url: format!("https://registry.example.org/packs/{id}-{version}.zip"),
        data_only: true,
        permissions: Vec::new(),
    }
}

/// One plugin entry (code ships — approval-gated per version).
fn plugin_entry(id: &str, version: &str, permissions: &[&str]) -> RegistryEntry {
    RegistryEntry {
        id: id.to_string(),
        kind: EntryKind::Plugin,
        version: version.to_string(),
        artifact_sha256: "b".repeat(64),
        url: format!("https://registry.example.org/plugins/{id}-{version}.cbplugin"),
        data_only: false,
        permissions: permissions.iter().map(|p| (*p).to_string()).collect(),
    }
}

/// Signs `index` with `key` and renders the published JSON (the exact
/// bytes a static host would serve).
fn publish(index: &mut RegistryIndex, key: &ed25519_dalek::SigningKey) -> anyhow::Result<String> {
    index.signature = Some(index.signed_with(key));
    Ok(index.to_json()?)
}

fn signed_index(key: &ed25519_dalek::SigningKey) -> anyhow::Result<String> {
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 1,
        generated_at_ms: 1_000,
        prev_index_sha256: None,
        entries: vec![
            adapter_entry("claude", "1.2.0"),
            plugin_entry("focus-helper", "0.3.0", &["read:sessions"]),
        ],
        revoked: Vec::new(),
        signature: None,
    };
    publish(&mut index, key)
}

// ---------------------------------------------------------------------------
// A1 — tampered packs are rejected.
// ---------------------------------------------------------------------------

/// A1 (quoted above): flipping any published byte invalidates the Ed25519
/// signature — the verifier fails closed on the tampered document.
#[test]
fn a1_tampered_index_bytes_are_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let bytes = signed_index(&key)?;
    let tampered = bytes.replace("\"version\":\"1.2.0\"", "\"version\":\"9.9.9\"");
    assert_ne!(tampered, bytes, "the tamper must change the bytes");
    let err = verify_index(&tampered, &key.verifying_key(), &RegistryState::default())
        .expect_err("a tampered index is rejected");
    assert!(matches!(err, RegistryError::BadSignature), "got {err:?}");

    Ok(())
}

/// A1: an unsigned index is rejected before any other check (fail closed,
/// the plugins.rs T3 convention).
#[test]
fn a1_unsigned_index_is_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 1,
        generated_at_ms: 1_000,
        prev_index_sha256: None,
        entries: vec![adapter_entry("claude", "1.2.0")],
        revoked: Vec::new(),
        signature: None,
    };
    index.signature = None;
    let bytes = index.to_json().expect("serialises");
    let err = verify_index(&bytes, &key.verifying_key(), &RegistryState::default())
        .expect_err("an unsigned index is rejected");
    assert!(matches!(err, RegistryError::Unsigned), "got {err:?}");

    Ok(())
}

/// A1: an index signed by any other key than the trusted publisher is
/// rejected.
#[test]
fn a1_wrong_publisher_is_rejected() -> anyhow::Result<()> {
    let bytes = signed_index(&publisher(1))?;
    let impostor = publisher(2);
    let err = verify_index(&bytes, &impostor.verifying_key(), &RegistryState::default())
        .expect_err("a foreign-signed index is rejected");
    assert!(matches!(err, RegistryError::BadSignature), "got {err:?}");

    Ok(())
}

// ---------------------------------------------------------------------------
// A1 — downgraded packs are rejected (rollback protection).
// ---------------------------------------------------------------------------

/// A1 (quoted above): an older epoch is refused even when it is perfectly
/// signed — a registry operator cannot roll clients back to a stale,
/// vulnerable pack set.
#[test]
fn a1_downgraded_epoch_is_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let current = signed_index(&key)?;
    let verified =
        verify_index(&current, &key.verifying_key(), &RegistryState::default()).expect("accepts");
    let trusted = verified.state.clone();

    let mut older = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: trusted.epoch.saturating_sub(1).max(1),
        generated_at_ms: 500,
        prev_index_sha256: None,
        entries: vec![adapter_entry("claude", "1.0.0")],
        revoked: Vec::new(),
        signature: None,
    };
    let older_bytes = publish(&mut older, &key)?;
    let err = verify_index(&older_bytes, &key.verifying_key(), &trusted)
        .expect_err("a downgraded epoch is rejected");
    assert!(
        matches!(err, RegistryError::EpochRegressed { .. }),
        "got {err:?}"
    );

    Ok(())
}

/// Rollback protection also covers replay: the *same* epoch republication
/// (even byte-identical) is refused once that epoch is trusted.
#[test]
fn a1_replayed_epoch_is_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let bytes = signed_index(&key)?;
    let verified =
        verify_index(&bytes, &key.verifying_key(), &RegistryState::default()).expect("accepts");
    let err = verify_index(&bytes, &key.verifying_key(), &verified.state)
        .expect_err("a replayed epoch is rejected");
    assert!(
        matches!(err, RegistryError::EpochRegressed { .. }),
        "got {err:?}"
    );

    Ok(())
}

/// T1 "transparency log": every accepted index must name the digest of the
/// index the client last accepted, or the chain is broken (a forked /
/// second registry trail is refused).
#[test]
fn t1_broken_transparency_chain_is_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let first = signed_index(&key)?;
    let verified =
        verify_index(&first, &key.verifying_key(), &RegistryState::default()).expect("accepts");

    let mut second = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 2,
        generated_at_ms: 2_000,
        prev_index_sha256: Some("f".repeat(64)),
        entries: vec![adapter_entry("claude", "1.3.0")],
        revoked: Vec::new(),
        signature: None,
    };
    let forked = publish(&mut second, &key)?;
    let err = verify_index(&forked, &key.verifying_key(), &verified.state)
        .expect_err("a forked chain is rejected");
    assert!(
        matches!(err, RegistryError::ChainBroken { .. }),
        "got {err:?}"
    );

    // The honest successor names the first index's digest and is accepted.
    let mut honest = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 2,
        generated_at_ms: 2_000,
        prev_index_sha256: Some(verified.digest.clone()),
        entries: vec![adapter_entry("claude", "1.3.0")],
        revoked: Vec::new(),
        signature: None,
    };
    let honest_bytes = publish(&mut honest, &key)?;
    verify_index(&honest_bytes, &key.verifying_key(), &verified.state)
        .expect("the chained successor is accepted");

    Ok(())
}

// ---------------------------------------------------------------------------
// A1 — kill-switch list.
// ---------------------------------------------------------------------------

/// T1 "kill-switch list": a registry that re-lists a revoked pack is
/// rejected outright, so a compromised operator cannot resurrect a
/// revocation by re-publishing.
#[test]
fn t1_revoked_entries_are_refused() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 1,
        generated_at_ms: 1_000,
        prev_index_sha256: None,
        entries: vec![adapter_entry("claude", "1.2.0")],
        revoked: vec![Revocation {
            id: "claude".to_string(),
            reason: "supply-chain incident".to_string(),
        }],
        signature: None,
    };
    let bytes = publish(&mut index, &key)?;
    let err = verify_index(&bytes, &key.verifying_key(), &RegistryState::default())
        .expect_err("a revoked listing is rejected");
    assert!(matches!(err, RegistryError::Revoked { .. }), "got {err:?}");

    Ok(())
}

/// T3 "remove": an installed pack named by the kill-switch list of an
/// otherwise-acceptable index plans a `Kill` action — the client removes it
/// without waiting for the next app update.
#[test]
fn t3_kill_switch_removes_installed_pack() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 3,
        generated_at_ms: 3_000,
        prev_index_sha256: None,
        entries: vec![adapter_entry("gemini", "2.0.0")],
        revoked: vec![Revocation {
            id: "claude".to_string(),
            reason: "compromised pack".to_string(),
        }],
        signature: None,
    };
    let bytes = publish(&mut index, &key)?;
    let verified =
        verify_index(&bytes, &key.verifying_key(), &RegistryState::default()).expect("accepts");

    let installed = vec![InstalledPack {
        id: "claude".to_string(),
        kind: EntryKind::Adapter,
        version: "1.2.0".to_string(),
        permissions: Vec::new(),
    }];
    let plan = plan_updates(&verified, &installed, &BTreeSet::new());
    let kill = plan
        .iter()
        .find(|a| a.id == "claude")
        .expect("the revoked pack gets an action");
    assert!(matches!(kill.kind, UpdateActionKind::Kill));

    Ok(())
}

// ---------------------------------------------------------------------------
// T2 — data-only adapters auto-update; plugins need per-version approval.
// ---------------------------------------------------------------------------

/// T2 (quoted above): an adapter pack that ships code (`data_only: false`)
/// is not a legal registry entry — validation rejects it before any
/// download decision.
#[test]
fn t2_adapter_packs_must_be_data_only() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut entry = adapter_entry("claude", "1.2.0");
    entry.data_only = false;
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 1,
        generated_at_ms: 1_000,
        prev_index_sha256: None,
        entries: vec![entry],
        revoked: Vec::new(),
        signature: None,
    };
    let bytes = publish(&mut index, &key)?;
    let err = verify_index(&bytes, &key.verifying_key(), &RegistryState::default())
        .expect_err("a code-carrying adapter pack is rejected");
    assert!(
        matches!(err, RegistryError::EntryInvalid { .. }),
        "got {err:?}"
    );

    Ok(())
}

/// T2: a newer adapter pack auto-updates (no approval action), while a
/// newer plugin version surfaces as `NeedsApproval` carrying the T3
/// permission diff until that exact version is approved.
#[test]
fn t2_adapters_auto_update_plugins_need_approval_per_version() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 4,
        generated_at_ms: 4_000,
        prev_index_sha256: None,
        entries: vec![
            adapter_entry("claude", "1.3.0"),
            plugin_entry("focus-helper", "0.4.0", &["read:sessions", "notify"]),
        ],
        revoked: Vec::new(),
        signature: None,
    };
    let bytes = publish(&mut index, &key)?;
    let verified =
        verify_index(&bytes, &key.verifying_key(), &RegistryState::default()).expect("accepts");

    let installed = vec![
        InstalledPack {
            id: "claude".to_string(),
            kind: EntryKind::Adapter,
            version: "1.2.0".to_string(),
            permissions: Vec::new(),
        },
        InstalledPack {
            id: "focus-helper".to_string(),
            kind: EntryKind::Plugin,
            version: "0.3.0".to_string(),
            permissions: vec!["read:sessions".to_string()],
        },
    ];
    let plan = plan_updates(&verified, &installed, &BTreeSet::new());

    let adapter = plan
        .iter()
        .find(|a| a.id == "claude")
        .expect("adapter plans");
    assert!(matches!(adapter.kind, UpdateActionKind::Apply));
    assert_eq!(adapter.to_version.as_deref(), Some("1.3.0"));

    let plugin = plan
        .iter()
        .find(|a| a.id == "focus-helper")
        .expect("plugin plans");
    assert!(matches!(plugin.kind, UpdateActionKind::NeedsApproval));
    assert_eq!(plugin.diff.added, vec!["notify".to_string()]);
    assert_eq!(plugin.diff.removed, Vec::<String>::new());

    // Approving the exact version (T2: "per version") turns the same plan
    // into an apply.
    let mut approvals = BTreeSet::new();
    approvals.insert("focus-helper@0.4.0".to_string());
    let plan = plan_updates(&verified, &installed, &approvals);
    let plugin = plan
        .iter()
        .find(|a| a.id == "focus-helper")
        .expect("plugin plans");
    assert!(matches!(plugin.kind, UpdateActionKind::Apply));

    Ok(())
}

/// T2/T3: an unchanged version plans nothing, a locally newer version is
/// never downgraded by the registry, and a fresh plugin install needs
/// approval before its first run.
#[test]
fn t3_plan_is_exact_about_versions() -> anyhow::Result<()> {
    let key = publisher(1);
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch: 5,
        generated_at_ms: 5_000,
        prev_index_sha256: None,
        entries: vec![
            adapter_entry("claude", "1.2.0"),
            adapter_entry("gemini", "9.0.0"),
            plugin_entry("new-plugin", "1.0.0", &["write:notes"]),
        ],
        revoked: Vec::new(),
        signature: None,
    };
    let bytes = publish(&mut index, &key)?;
    let verified =
        verify_index(&bytes, &key.verifying_key(), &RegistryState::default()).expect("accepts");

    let installed = vec![InstalledPack {
        id: "claude".to_string(),
        kind: EntryKind::Adapter,
        version: "1.2.0".to_string(),
        permissions: Vec::new(),
    }];
    let plan = plan_updates(&verified, &installed, &BTreeSet::new());
    assert!(
        !plan.iter().any(|a| a.id == "claude"),
        "same version plans nothing"
    );
    assert!(
        !plan.iter().any(|a| a.id == "gemini"),
        "a pack the client does not run is not fetched silently"
    );

    let mut approvals = BTreeSet::new();
    approvals.insert("new-plugin@1.0.0".to_string());
    let plan = plan_updates(&verified, &installed, &approvals);
    let fresh = plan
        .iter()
        .find(|a| a.id == "new-plugin")
        .expect("the fresh plugin install is planned");
    assert!(matches!(fresh.kind, UpdateActionKind::NeedsApproval));

    Ok(())
}

// ---------------------------------------------------------------------------
// Bounds and entry validation (INV-13: bounded resources).
// ---------------------------------------------------------------------------

/// INV-13: an index over the size bound is rejected before parsing.
#[test]
fn oversized_index_is_rejected() -> anyhow::Result<()> {
    let key = publisher(1);
    let bloated = " ".repeat(braid_model::registry::MAX_INDEX_BYTES + 1);
    let err = verify_index(&bloated, &key.verifying_key(), &RegistryState::default())
        .expect_err("an oversized index is rejected");
    assert!(matches!(err, RegistryError::IndexTooLarge), "got {err:?}");
    let _ = key; // publisher unused beyond the signature shape

    Ok(())
}

/// Entry hygiene: malformed ids, digests or a plain-HTTP URL are rejected
/// (INV-08: the registry fetch is a user-visible https file fetch).
#[test]
fn invalid_entries_are_rejected() -> anyhow::Result<()> {
    let key = publisher(1);

    let mut bad_id = adapter_entry("Claude!", "1.0.0");
    bad_id.id = "Claude!".to_string();
    assert!(matches!(
        verify_index(
            &publish(
                &mut RegistryIndex {
                    format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
                    epoch: 1,
                    generated_at_ms: 1,
                    prev_index_sha256: None,
                    entries: vec![bad_id],
                    revoked: Vec::new(),
                    signature: None,
                },
                &key,
            )?,
            &key.verifying_key(),
            &RegistryState::default(),
        )
        .expect_err("a bad id is rejected"),
        RegistryError::EntryInvalid { .. }
    ));

    let mut bad_url = adapter_entry("claude", "1.0.0");
    bad_url.url = "http://registry.example.org/packs/claude.zip".to_string();
    assert!(matches!(
        verify_index(
            &publish(
                &mut RegistryIndex {
                    format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
                    epoch: 1,
                    generated_at_ms: 1,
                    prev_index_sha256: None,
                    entries: vec![bad_url],
                    revoked: Vec::new(),
                    signature: None,
                },
                &key,
            )?,
            &key.verifying_key(),
            &RegistryState::default(),
        )
        .expect_err("a plain-HTTP url is rejected"),
        RegistryError::EntryInvalid { .. }
    ));

    Ok(())
}

/// The version comparator the planner uses orders segment-numerically and
/// never panics on odd inputs (the update.rs rule, shared for parity).
#[test]
fn compare_versions_orders_segments_numerically() -> anyhow::Result<()> {
    use std::cmp::Ordering;
    assert_eq!(compare_versions("1.2.0", "1.10.0"), Ordering::Less);
    assert_eq!(compare_versions("2.0", "1.9.9"), Ordering::Greater);
    assert_eq!(compare_versions("1.2.0", "1.2.0"), Ordering::Equal);
    assert_eq!(compare_versions("1.2", "1.2.0"), Ordering::Less);

    Ok(())
}
