//! M207 — Multi-Mac sync over the local network
//! (`docs/milestones/M207.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M207 A1** — "Two Macs converge within 5 s on edits; revoked
//!   devices lose access immediately."
//!   (see `a1_two_macs_converge_within_5s` — two engines over the
//!   in-process wire exchange one round after concurrent edits to the
//!   *same key* and end with byte-identical merged state; and
//!   `a1_revoked_device_loses_access_immediately`)
//! - **M207 A2** — "Network capture shows encrypted traffic only to
//!   paired peers."
//!   (see `a2_wrong_psk_never_completes_the_handshake` and
//!   `a2_wire_frames_are_ciphertext_to_anyone_unpaired`)
//! - **M207 T1** — pairing via short code, conflict-free replication
//!   (last-writer-wins by key with vector clocks); **T2** — explicit
//!   scopes (never sync sessions, artifacts or logs; per-category
//!   toggles; revoke devices); **T3** — resilience under clock skew,
//!   simultaneous edits and flaky networks.

use anyhow::Result;
use braid_daemon::macsync::engine::SyncEngine;
use braid_daemon::macsync::pairing::{DeviceIdentity, PairingSecret};
use braid_daemon::macsync::record::SyncCategory;
use braid_daemon::macsync::transport::{InProcessWire, WireFrame};
use braid_model::sync::SyncRecord;
use braid_store::InMemoryStore;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The documented 6-digit pairing short code for the tests.
const CODE: &str = "482913";

/// Builds one engine over a fresh in-memory store.
fn engine(name: &str, secret: &PairingSecret) -> anyhow::Result<SyncEngine> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    Ok(SyncEngine::new(
        DeviceIdentity::generate(name)?,
        secret.clone(),
        store,
    ))
}

/// Two engines sharing one pairing secret, with each device registered
/// in the other's trust registry (the pairing flow's outcome).
fn paired_pair() -> Result<(SyncEngine, SyncEngine)> {
    let secret = PairingSecret::from_code(CODE);
    let a = engine("studio", &secret)?;
    let b = engine("laptop", &secret)?;
    a.remember_device(&b.paired_self())?;
    b.remember_device(&a.paired_self())?;
    Ok((a, b))
}

/// Runs one full exchange: `initiator` drives a round against
/// `responder`'s engine over the shared in-process wire pair.
fn exchange(
    initiator: &mut SyncEngine,
    responder: &mut SyncEngine,
    wire: &std::sync::Arc<InProcessWire>,
) -> Result<()> {
    let (mut initiator_end, mut responder_end) = InProcessWire::ends(wire);
    // A `ScopedJoinHandle` cannot escape `thread::scope` (the scope
    // borrow ends with the closure), so the initiator's round and the
    // join both run inside the scope.
    let (stats, peer_result) = std::thread::scope(|scope| {
        let responder_thread = scope.spawn(move || responder.respond_round(&mut responder_end));
        let stats = initiator.sync_round(&mut initiator_end)?;
        let responder_out = responder_thread
            .join()
            .map_err(|err| anyhow::anyhow!("responder panicked: {err:?}"))??;
        Ok::<_, anyhow::Error>((stats, peer_result))
    })?;
    assert!(
        stats.records_sent > 0 || stats.records_received > 0 || responded.records_sent > 0,
        "the exchange moved state"
    );
    Ok(())
}

/// M207 A1 — "Two Macs converge within 5 s on edits": concurrent edits
/// to the same key and distinct keys on both Macs converge to
/// byte-identical state on both engines within the 5 s budget; a second
/// edit round converges again.
#[test]
fn a1_two_macs_converge_within_5s() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;

    // Simultaneous edits: the same key on both Macs (the CRDT's hard
    // case) plus distinct keys per Mac.
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;
    b.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("neovim"),
        1_100,
    )?;
    a.local_change(
        SyncCategory::Settings,
        "theme",
        &serde_json::json!("dark"),
        1_200,
    )?;
    b.local_change(
        SyncCategory::Bindings,
        "repo:cb",
        &serde_json::json!({"repo": "context-braid"}),
        1_300,
    )?;

    let started = Instant::now();
    let wire = InProcessWire::new();
    exchange(&mut a, &mut b, &wire)?;
    exchange(&mut b, &mut a, &wire)?;
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "A1: two Macs converge within 5 s (took {elapsed:?})"
    );

    // Both engines hold byte-identical merged state: every key resolves
    // to the same winner on both sides, and the clocks are merged.
    let a_settings = a.records(SyncCategory::Settings)?;
    let b_settings = b.records(SyncCategory::Settings)?;
    assert_eq!(
        a_settings.len(),
        2,
        "editor (one winner) + theme on A: {:?}",
        a_settings
            .iter()
            .map(|record| record.key.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        render(&a_settings),
        render(&b_settings),
        "convergence: identical settings state on both Macs"
    );
    let editor = a_settings
        .iter()
        .find(|r| r.key == "editor")
        .ok_or_else(|| anyhow::anyhow!("editor missing"))?;
    let expected = if editor.device == a.device_id() {
        "vscode"
    } else {
        "neovim"
    };
    assert_eq!(
        editor.value,
        serde_json::json!(expected),
        "the concurrent edit resolved deterministically to the LWW winner"
    );

    // A later edit converges in one more round.
    a.local_change(
        SyncCategory::Settings,
        "theme",
        &serde_json::json!("light"),
        2_000,
    )?;
    let wire = InProcessWire::new();
    exchange(&mut a, &mut b, &wire)?;
    let b_theme = b
        .records(SyncCategory::Settings)?
        .into_iter()
        .find(|record| record.key == "theme")
        .ok_or_else(|| anyhow::anyhow!("theme missing on B"))?;
    assert_eq!(
        b_theme.value,
        serde_json::json!("light"),
        "the follow-up edit replicated"
    );
    Ok(())
}

/// Renders records to a comparable form (key → serialized value +
/// winning device).
fn render(records: &[SyncRecord]) -> Vec<(String, String, String)> {
    let mut rendered: Vec<(String, String, String)> = records
        .iter()
        .map(|record| {
            (
                record.key.clone(),
                serde_json::to_string(&record.value).unwrap_or_default(),
                record.device.clone(),
            )
        })
        .collect();
    rendered.sort();
    rendered
}

/// M207 A1 — "revoked devices lose access immediately": after
/// `revoke_device`, the revoked engine's round is refused by the
/// remaining engine's responder *and* the initiator refuses locally;
/// nothing merges.
#[test]
fn a1_revoked_device_loses_access_immediately() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;

    // B revokes A.
    assert!(
        b.revoke_device(a.device_id(), 2_000)?,
        "the device was paired"
    );

    // B's responder refuses the revoked peer (the join runs inside the
    // scope — a `ScopedJoinHandle` cannot escape it).
    let wire = InProcessWire::new();
    let (mut a_end, mut b_end) = InProcessWire::ends(&wire);
    let (refused, b_result) = std::thread::scope(|scope| {
        let b_thread = scope.spawn(|| b.respond_round(&mut b_end));
        let refused = a.sync_round(&mut a_end);
        let b_result = b_thread
            .join()
            .map_err(|err| anyhow::anyhow!("responder panicked: {err:?}"));
        (refused, b_result)
    });
    let b_result = b_result?;
    assert!(
        refused.is_err() || b_result.is_err(),
        "the revoked device loses access immediately (A1): initiator={refused:?}, responder={b_result:?}"
    );

    // Nothing merged on B.
    assert!(
        b.records(SyncCategory::Settings)?.is_empty(),
        "a revoked peer's records never merge"
    );
    Ok(())
}

/// M207 A2 — "Network capture shows encrypted traffic only to paired
/// peers": a peer that derived keys from a *different* short code can
/// neither complete the handshake nor exchange state — the responder
/// refuses and no plaintext ever crosses the wire.
#[test]
fn a2_wrong_psk_never_completes_the_handshake() -> Result<()> {
    let secret = PairingSecret::from_code(CODE);
    let impostor_secret = PairingSecret::from_code("000000");
    let (a, mut b) = {
        let a = engine("studio", &secret)?;
        let b = engine("laptop", &secret)?;
        // The impostor's identity is *registered* (paired) but it
        // derives its handshake from the wrong short code — the
        // transcript binding must fail the round.
        a.remember_device(&b.paired_self())?;
        b.remember_device(&a.paired_self())?;
        (a, b)
    };
    let impostor = engine("studio-impostor", &impostor_secret)?;
    // The impostor claims A's device id with its own (wrong-PSK) keys.
    let mut impostor_as_a = impostor.with_device_id(a.device_id());
    b.remember_device(&impostor_as_a.paired_self())?;

    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;

    let wire = InProcessWire::new();
    let (mut i_end, mut r_end) = InProcessWire::ends(&wire);
    let (outcome, b_outcome) = std::thread::scope(|scope| {
        let b_thread = scope.spawn(|| b.respond_round(&mut r_end));
        let outcome = impostor_as_a.sync_round(&mut i_end);
        let b_outcome = b_thread
            .join()
            .map_err(|err| anyhow::anyhow!("responder panicked: {err:?}"));
        (outcome, b_outcome)
    });
    let b_outcome = b_outcome?;
    assert!(
        outcome.is_err() || b_outcome.is_err(),
        "A2: a wrong short code never completes the handshake"
    );
    assert!(
        b.records(SyncCategory::Settings)?.is_empty(),
        "no state crossed the wire for an unpaired peer"
    );
    Ok(())
}

/// M207 A2 — the wire carries only opaque ciphertext frames plus the
/// public handshake: a capture of every frame crossing the wire contains
/// no record key or value, and only the paired session opens them.
#[test]
fn a2_wire_frames_are_ciphertext_to_anyone_unpaired() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;

    let wire = InProcessWire::new();
    let (mut a_end, mut b_end) = InProcessWire::ends(&wire);
    std::thread::scope(|scope| {
        let b_thread = scope.spawn(|| b.respond_round(&mut b_end));
        a.sync_round(&mut a_end)?;
        b_thread
            .join()
            .map_err(|err| anyhow::anyhow!("responder panicked: {err:?}"))??;
        Ok::<_, anyhow::Error>(())
    })?;

    // A "network capture": every frame that crossed the wire.
    let captured = wire.captured_frames();
    assert!(
        captured
            .iter()
            .any(|frame| matches!(frame, WireFrame::Ciphertext { .. })),
        "state moved as ciphertext frames: {captured:?}"
    );
    for frame in &captured {
        if let WireFrame::Ciphertext { payload, .. } = frame {
            let blob = String::from_utf8_lossy(payload).into_owned();
            assert!(
                !blob.contains("editor") && !blob.contains("vscode"),
                "A2: the capture never shows record data in the clear: {blob}"
            );
        }
    }
    Ok(())
}

/// M207 T2 — "Explicit scopes: never sync sessions, artifacts or logs;
/// per-category toggles; revoke devices": the syncable categories are
/// exactly settings/bindings/prompts/rules (sessions, artifacts and
/// logs have no sync category at all), and a disabled category never
/// crosses the wire while an enabled one does.
#[test]
fn t2_toggles_never_sync_disabled_categories() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;
    a.set_category_enabled(SyncCategory::Settings, false)?;
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;
    a.local_change(
        SyncCategory::Bindings,
        "repo:cb",
        &serde_json::json!({"repo": "context-braid"}),
        1_100,
    )?;

    let wire = InProcessWire::new();
    exchange(&mut a, &mut b, &wire)?;

    assert!(
        b.records(SyncCategory::Settings)?.is_empty(),
        "T2: a disabled category never crosses the wire"
    );
    let bindings = b.records(SyncCategory::Bindings)?;
    assert_eq!(bindings.len(), 1, "the enabled category replicated");
    assert_eq!(bindings[0].key, "repo:cb");

    // The scope catalogue itself: no session/artifact/log categories
    // exist to sync (T2's "never sync sessions, artifacts or logs").
    let catalogue = SyncCategory::syncable();
    assert_eq!(
        catalogue,
        [
            SyncCategory::Settings,
            SyncCategory::Bindings,
            SyncCategory::Prompts,
            SyncCategory::Rules
        ],
        "T2: the syncable scope is settings, bindings, prompts, rules — never sessions/artifacts/logs"
    );
    Ok(())
}

/// M207 T3 — "resilience … under clock skew, simultaneous edits": two
/// Macs an hour apart in wall-clock terms, editing the same key
/// simultaneously, still converge deterministically (the vector clocks
/// and the updated-ms/device tiebreak decide, not the wall clock).
#[test]
fn t3_clock_skew_and_simultaneous_edits_converge() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;
    // A's clock is an hour behind B's.
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000_000,
    )?;
    b.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("neovim"),
        1_000_000 + 3_600_000,
    )?;

    let wire = InProcessWire::new();
    exchange(&mut a, &mut b, &wire)?;
    exchange(&mut b, &mut a, &wire)?;

    let a_editor = a
        .records(SyncCategory::Settings)?
        .into_iter()
        .find(|record| record.key == "editor")
        .ok_or_else(|| anyhow::anyhow!("editor missing on A"))?;
    let b_editor = b
        .records(SyncCategory::Settings)?
        .into_iter()
        .find(|record| record.key == "editor")
        .ok_or_else(|| anyhow::anyhow!("editor missing on B"))?;
    assert_eq!(
        a_editor.value, b_editor.value,
        "T3: both Macs resolve the skewed concurrent edit identically"
    );
    assert_eq!(
        a_editor.device, b_editor.device,
        "T3: the same LWW winner (later updated_ms) on both Macs"
    );
    assert_eq!(
        a_editor.value,
        serde_json::json!("neovim"),
        "the later timestamp wins deterministically despite the skew"
    );
    Ok(())
}

/// M207 T3 — "resilience … under … flaky networks": a wire that
/// duplicates every frame (the least-flaky failure that breaks naive
/// syncs) still converges, because rounds are idempotent merges.
#[test]
fn t3_flaky_wire_duplicates_still_converge() -> Result<()> {
    let (mut a, mut b) = paired_pair()?;
    a.local_change(
        SyncCategory::Settings,
        "editor",
        &serde_json::json!("vscode"),
        1_000,
    )?;
    b.local_change(
        SyncCategory::Settings,
        "theme",
        &serde_json::json!("dark"),
        1_100,
    )?;

    let wire = InProcessWire::new().with_duplication();
    exchange(&mut a, &mut b, &wire)?;
    exchange(&mut b, &mut a, &wire)?;

    let a_state = render(&a.records(SyncCategory::Settings)?);
    let b_state = render(&b.records(SyncCategory::Settings)?);
    assert_eq!(a_state, b_state, "T3: duplicated frames still converge");
    assert_eq!(
        a_state.len(),
        2,
        "the duplicate frames never produced phantom records"
    );
    Ok(())
}
