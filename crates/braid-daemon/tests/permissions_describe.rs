//! M97 — Permissions center (`docs/milestones/M97.md`).
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M97.md`:
//! > **T1.** Show per-permission status, why needed, what stops working, a
//! > "Grant" button with the right System Settings deep link, and live
//! > re-check on return.
//! > **T2.** Detect "granted but stale after update" and guide re-grant;
//! > link into `doctor`.
//! > **A1.** Each permission state transition is reflected within 2 s of
//! > the user returning to the app.
//! > **A2.** Reduced-mode behaviour is documented per permission and
//! > covered by tests.
//!
//! The seam is the daemon's real `permissions.describe` protocol v2 read
//! over a spawned registry behind a real `AF_UNIX` server (the same rig
//! the settings-family tests use): every answer re-probes the platform
//! probe (A1's live re-check — no cached state is served), carries the
//! T1 per-permission catalogue (status, why, what stops working, the
//! System Settings deep link) and the T2 stale-grant flag computed from
//! the persisted grant ledger against the M22 update state. INV-15: an
//! unscripted probe kind stays `unknown` — never guessed as granted.

use braid_model::BraidConfig;
use braid_platform::{
    FakePlatform, PermissionKind as FakePermissionKind, PermissionState as FakePermissionState,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan lines this milestone pins (M97 T1/T2/A1).
const M97_T1: &str = "Show per-permission status, why needed, what stops working, a \"Grant\" \
     button with the right System Settings deep link, and live re-check on return.";
const M97_T2: &str =
    "Detect \"granted but stale after update\" and guide re-grant; link into `doctor`.";
const M97_A1: &str = "Each permission state transition is reflected within 2 s of the user \
     returning to the app.";

struct Rig {
    sock: PathBuf,
    run_dir: PathBuf,
    probe: Arc<braid_platform::FakePermissionProbe>,
    clock: Arc<braid_platform::FakeClock>,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket with the config's socket path
/// pinned into the scratch run dir — the run-dir files (the M97 grant
/// ledger, the M22 update state) land where the describe reads them.
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m97-permissions-{tag}-"))
        .tempdir()?;
    let sock = dir.path().join("braid.sock");
    let mut config = BraidConfig::default();
    config.daemon.socket_path = sock.to_string_lossy().into_owned();
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig {
                heartbeat_ms: braid_daemon::protocol_v2::HEARTBEAT_MS,
                user_config_path: None,
            },
        )
        .await;
    });
    Ok(Rig {
        sock,
        run_dir: dir.path().to_path_buf(),
        probe: fake.permissions.clone(),
        clock: fake.clock.clone(),
        _dir: dir,
    })
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn request(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let stream = reader.get_mut();
    stream
        .write_all(
            json!({
                "v": 2,
                "id": id,
                "kind": "request",
                "method": method,
                "params": params,
            })
            .to_string()
            .as_bytes(),
        )
        .await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line.trim().is_empty() {
            anyhow::bail!("connection closed before a reply arrived");
        }
        let reply: Value = serde_json::from_str(line.trim())?;
        if reply["kind"] == "event" {
            continue;
        }
        if reply["id"] != json!(id) {
            continue;
        }
        return Ok(reply);
    }
}

/// Opens the app session the permissions center speaks on.
async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    let reply = request(
        reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "session.open answers: {reply}");
    Ok(())
}

/// One `permissions.describe` round trip; the parsed entry for `kind`.
async fn described_entry(reader: &mut BufReader<UnixStream>, kind: &str) -> anyhow::Result<Value> {
    let reply = request(reader, "p", "permissions.describe", json!({})).await?;
    assert_eq!(reply["kind"], "response", "describe answers: {reply}");
    let entries = reply["result"]["permissions"]
        .as_array()
        .expect("permissions array");
    entries
        .iter()
        .find(|entry| entry["kind"] == json!(kind))
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no {kind} entry in {reply}"))
}

/// T1's per-permission catalogue: every entry carries the status, why the
/// cockpit needs it, the honest reduced-mode list (A2), the doctor remedy
/// key and the System Settings deep link the Grant button opens.
#[tokio::test]
async fn describe_carries_the_per_permission_catalogue() -> anyhow::Result<()> {
    let rig = spawn("catalogue").await?;
    rig.clock.set_millis(1_000);
    rig.probe.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Granted,
    );
    rig.probe.set_state(
        FakePermissionKind::ScreenRecording,
        FakePermissionState::Denied,
    );
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let reply = request(&mut reader, "p1", "permissions.describe", json!({})).await?;
    assert_eq!(reply["kind"], "response", "describe answers: {reply}");
    let entries = reply["result"]["permissions"]
        .as_array()
        .expect("permissions array");
    // M111 T3 (8e38b825) grew the catalogue by the notification-
    // authorization row — the center is the "clear UI" half of the M111
    // handling — so the M97 T1 pin covers all three tracked kinds.
    assert_eq!(entries.len(), 3, "all tracked kinds answer");
    assert!(
        reply["result"]["checked_at_ms"].as_u64().unwrap_or(0) > 0,
        "the probe run is stamped"
    );

    let ax = described_entry(&mut reader, "accessibility").await?;
    assert_eq!(ax["state"], json!("granted"), "{M97_T1}");
    assert!(
        !ax["why"].as_str().unwrap_or_default().is_empty(),
        "the row says why the permission is needed"
    );
    assert!(
        !ax["degrades"].as_array().unwrap_or(&vec![]).is_empty(),
        "A2: the reduced-mode behaviour is documented per permission"
    );
    assert_eq!(ax["guidance_key"], json!("remedy.tcc.accessibility"));
    assert!(
        ax["deep_link"]
            .as_str()
            .unwrap_or_default()
            .contains("Privacy_Accessibility"),
        "the Grant button deep-links the right System Settings pane"
    );
    assert_eq!(ax["stale"], json!(false), "no update ledger, no staleness");

    let screen = described_entry(&mut reader, "screen_recording").await?;
    assert_eq!(screen["state"], json!("denied"));
    assert!(
        screen["deep_link"]
            .as_str()
            .unwrap_or_default()
            .contains("Privacy_ScreenCapture"),
        "each kind deep-links its own TCC pane"
    );

    // M111 T3: the alert-delivery row carries the same per-permission
    // catalogue fields as the two TCC kinds.
    let notifications = described_entry(&mut reader, "notifications").await?;
    assert!(
        !notifications["why"].as_str().unwrap_or_default().is_empty(),
        "the alert path says why it needs the authorization"
    );
    assert!(
        !notifications["degrades"]
            .as_array()
            .unwrap_or(&vec![])
            .is_empty(),
        "A2: the reduced-mode behaviour is documented for the alert path"
    );
    assert_eq!(
        notifications["guidance_key"],
        json!("remedy.notifications.auth")
    );
    assert!(
        notifications["deep_link"]
            .as_str()
            .unwrap_or_default()
            .contains("preference.notifications"),
        "the Grant button deep-links the notifications System Settings pane"
    );
    Ok(())
}

/// A1's live re-check: every describe re-probes — a state flip is
/// reflected on the very next answer (the app refreshes on return; the
/// 2 s window is the activation hook, the daemon never serves cached
/// state). INV-15: the unscripted kind stays `unknown`.
#[tokio::test]
async fn describe_rechecks_the_probe_on_every_call() -> anyhow::Result<()> {
    let rig = spawn("recheck").await?;
    rig.clock.set_millis(5_000);
    rig.probe.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Granted,
    );
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let before = described_entry(&mut reader, "accessibility").await?;
    assert_eq!(before["state"], json!("granted"));

    // The user revokes in System Settings and returns to the app — the
    // next describe (the activation refresh) answers the new state.
    rig.probe.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Denied,
    );
    rig.clock.advance(100);
    let after = described_entry(&mut reader, "accessibility").await?;
    assert_eq!(
        after["state"],
        json!("denied"),
        "{M97_A1} — the transition is reflected on the next answer"
    );
    assert!(
        after["checked_at_ms"].is_null(),
        "checked_at_ms lives on the result, not the rows"
    );

    // INV-15: screen recording is unscripted — unknown, never guessed.
    let screen = described_entry(&mut reader, "screen_recording").await?;
    assert_eq!(screen["state"], json!("unknown"));
    assert_eq!(screen["stale"], json!(false), "unknown is never stale");
    Ok(())
}

/// T2's stale-grant detection: a grant observed before the last applied
/// update may have been reset by the re-sign (the M0 ad-hoc signature
/// finding) — the describe flags it against the M22 update state and the
/// persisted grant ledger; a grant confirmed after the update is not
/// stale (positive evidence only, never a guess).
#[tokio::test]
async fn stale_grant_is_flagged_against_the_update_state() -> anyhow::Result<()> {
    let rig = spawn("stale").await?;
    // The grant was confirmed at 1_000; the update applied at 2_000; the
    // probe answers granted now (5_000) — the recorded grant predates the
    // update, so the grant is stale until the user re-grants (or the
    // daemon re-confirms the grant after the update).
    braid_daemon::permissions_ledger::record_grants(
        &rig.run_dir,
        &["accessibility".to_string()],
        1_000,
    )?;
    braid_daemon::update::write_update_state(
        &rig.run_dir,
        &braid_daemon::update::UpdateState {
            status: braid_daemon::update::UpdateOutcome::Applied,
            version: "0.5.0-beta.2".to_string(),
            epoch_ms: 2_000,
        },
    )?;
    rig.clock.set_millis(5_000);
    rig.probe.set_state(
        FakePermissionKind::Accessibility,
        FakePermissionState::Granted,
    );
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;

    let stale = described_entry(&mut reader, "accessibility").await?;
    assert_eq!(
        stale["stale"],
        json!(true),
        "{M97_T2} — granted-but-stale is flagged for re-grant guidance"
    );
    assert_eq!(
        stale["guidance_key"],
        json!("remedy.tcc.stale"),
        "the stale row guides re-grant through the doctor remedy"
    );

    // The describe itself re-confirmed the grant at 5_000 (> 2_000) — the
    // NEXT answer is not stale anymore: the flag is positive evidence,
    // cleared by an observation, not sticky pessimism.
    let fresh = described_entry(&mut reader, "accessibility").await?;
    assert_eq!(
        fresh["stale"],
        json!(false),
        "a grant confirmed after the update is not stale"
    );
    Ok(())
}

/// A grant confirmed after the last update is never flagged — the ledger
/// timestamp is positive evidence, and a missing update state (no update
/// ever applied) means no staleness claim at all.
#[tokio::test]
async fn fresh_grant_without_update_is_never_stale() -> anyhow::Result<()> {
    let rig = spawn("fresh").await?;
    rig.clock.set_millis(9_000);
    braid_daemon::permissions_ledger::record_grants(
        &rig.run_dir,
        &["screen_recording".to_string()],
        9_000,
    )?;
    rig.probe.set_state(
        FakePermissionKind::ScreenRecording,
        FakePermissionState::Granted,
    );
    let mut reader = connect(&rig.sock).await?;
    open_session(&mut reader).await?;
    let entry = described_entry(&mut reader, "screen_recording").await?;
    assert_eq!(entry["stale"], json!(false));
    Ok(())
}
