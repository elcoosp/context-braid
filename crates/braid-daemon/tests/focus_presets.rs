//! M117 tests — Focus-mode policy presets through the real protocol seams
//! (`docs/milestones/M117.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the plan):
//! - **M117 A1** — "Entering a Focus mode applies the mapped preset within
//!   1 s and reverts on exit."
//! - **M117 A2** — "Controls degrade gracefully on unsupported OS
//!   versions." (the Swift-side availability gates; the daemon contract
//!   they ride is pinned here: an unmapped mode is an honest no-op, never
//!   an error, and a preset that pauses reports the quiet set.)
//! - **M117 T1** — "Focus Filter intent that switches notification policy
//!   sets per Focus."
//! - **M117 T2** — "Settings to map Focus modes to policy presets." (the
//!   mapping rides the `config.set` write seam, validated like the M114
//!   sound keys.)
//! - **M117 T3** — "Tests for policy switching via intents."
//!
//! The seam is the real one: the v2 socket (the M115/M116 rig pattern) —
//! the same wire the macOS `SetFocusFilterIntent` performs against — plus
//! the production delivery tail proving the switched set actually gates a
//! banner. A file-backed store is wired so the config write seam persists
//! like production.

use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m117-focus-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
    registry: braid_daemon::RegistryHandle,
    _daemon: braid_daemon::Daemon,
}

/// Boots a daemon over a real Unix socket with the production delivery
/// tail (not a test double). `cfg` carries the focus map/presets the test
/// pins — the same model types the user config file carries in production.
async fn rig_with(tag: &str, cfg: BraidConfig) -> anyhow::Result<Rig> {
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let (store, notice) = braid_store::SqliteStore::open(&temp_dir(tag)?.join("braid.db"))?;
    assert!(
        matches!(notice, braid_store::RecoveryNotice::Clean),
        "the test database must open clean: {notice:?}"
    );
    let daemon =
        braid_daemon::Daemon::start_with_store(cfg, tx, fake.handles(), Arc::new(store)).await?;
    let registry = daemon.registry.clone();
    let serve_registry = daemon.registry.clone();
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, serve_registry).await;
    });
    Ok(Rig {
        fake,
        sock,
        registry,
        _daemon: daemon,
    })
}

async fn connect(sock: &PathBuf) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn send_json(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

/// Reads until the next response envelope — the v2 socket interleaves pump
/// events (pushes) between replies, so the events observed on the way are
/// buffered into `pending` (the M115 rig pattern) and stay observable.
async fn read_response(
    reader: &mut BufReader<UnixStream>,
    pending: &mut Vec<Value>,
) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no response envelope arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for a response");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["kind"] == "response" || value["kind"] == "error" {
            return Ok(value);
        }
        pending.push(value);
    }
}

async fn handshake(
    reader: &mut BufReader<UnixStream>,
    pending: &mut Vec<Value>,
    role: &str,
) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    read_response(reader, pending).await
}

fn request(id: &str, method: &str, params: &Value) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params})
}

/// One tab payload for the sync bursts (the M116 rig shape — the
/// repo-name mention clears the M69 bind threshold).
fn tab(status: AgentStatus, now_ms: u64, tab_id: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 301,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example/demowidget/c/abc123".into(),
        title: "demowidget — agent".into(),
        context_snippet: "Working".into(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: Some(format!("conv-{tab_id}")),
        remote_host: None,
    }
}

/// One sync burst that reports `tabs` at `now_ms` (the reporter role).
async fn sync_tabs(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    reporter_pending: &mut Vec<Value>,
    id: &str,
    tabs: &[TabContextPayload],
    now_ms: u64,
) -> anyhow::Result<()> {
    rig.fake.clock.set_millis(now_ms);
    let params = json!({
        "browser": "chrome",
        "profile_id": "default",
        "tabs": tabs,
    });
    send_json(reporter, &request(id, "tab.sync", &params)).await?;
    let reply = read_response(reporter, reporter_pending).await?;
    assert_eq!(reply["kind"], "response", "tab.sync must succeed: {reply}");
    Ok(())
}

/// Drains the buffered events and asserts none is `event` — the
/// sleep-free absence proof: on one connection the pump serializes, so the
/// response to a request sent *after* the deliveries arrives after any
/// push they generated (a silenced tail can never precede the marker).
fn assert_no_event(pending: &[Value], event: &str) {
    assert!(
        !pending.iter().any(|value| value["event"] == event),
        "the {event} push must not arrive while the focus preset gates delivery: {pending:?}"
    );
}

/// Waits for the next event named `event` (the delivery push after the
/// gate reopens).
async fn wait_event(
    reader: &mut BufReader<UnixStream>,
    event: &str,
    pending: &mut Vec<Value>,
) -> anyhow::Result<Value> {
    if let Some(at) = pending.iter().position(|value| value["event"] == event) {
        return Ok(pending.remove(at));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no {event} event arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for {event}");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["event"] == event {
            return Ok(value);
        }
        pending.push(value);
    }
}

/// The app-role socket client (open + notify subscribe) — the same role
/// the macOS `SetFocusFilterIntent` performs with.
async fn app_client(rig: &Rig, pending: &mut Vec<Value>) -> anyhow::Result<BufReader<UnixStream>> {
    let mut app = connect(&rig.sock).await?;
    let open = handshake(&mut app, pending, "app").await?;
    assert_eq!(open["kind"], "response", "app handshake must succeed");
    send_json(&mut app, &request("n1", "notify.subscribe", &json!({}))).await?;
    let reply = read_response(&mut app, pending).await?;
    assert_eq!(reply["kind"], "response", "subscribe must succeed: {reply}");
    Ok(app)
}

/// One extension-role reporter connection (the delivery tail's input).
async fn reporter_client(rig: &Rig) -> anyhow::Result<(BufReader<UnixStream>, Vec<Value>)> {
    let mut reporter = connect(&rig.sock).await?;
    let mut pending: Vec<Value> = Vec::new();
    let open = handshake(&mut reporter, &mut pending, "extension").await?;
    assert_eq!(open["kind"], "response", "extension handshake must succeed");
    Ok((reporter, pending))
}

/// Drives the burst rhythm that delivers one NeedsAttention banner (the
/// M115 rhythm: two working confirmations, then the attention status).
async fn deliver_attention_banner(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    reporter_pending: &mut Vec<Value>,
    tab_id: i64,
    at: u64,
) -> anyhow::Result<()> {
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "warm",
        &[tab(AgentStatus::Working, at, tab_id)],
        at,
    )
    .await?;
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "warm-2",
        &[tab(AgentStatus::Working, at + 1_500, tab_id)],
        at + 1_500,
    )
    .await?;
    sync_tabs(
        rig,
        reporter,
        reporter_pending,
        "alert",
        &[tab(AgentStatus::NeedsAttention, at + 3_000, tab_id)],
        at + 3_000,
    )
    .await?;
    Ok(())
}

/// The rig's config with one focus preset (`deep_work` pauses every
/// banner) and one mapped mode (`work`), the exact shape the settings
/// map (T2) and the filter intent's parameter carry.
fn rig_config() -> BraidConfig {
    let mut cfg = BraidConfig::default();
    cfg.notifications.focus.presets.insert(
        "deep_work".to_string(),
        braid_model::config_notify::FocusPreset {
            paused: true,
            enable: Vec::new(),
            disable: Vec::new(),
        },
    );
    cfg.notifications
        .focus
        .map
        .insert("work".to_string(), "deep_work".to_string());
    cfg
}

/// M117 A1 — "Entering a Focus mode applies the mapped preset within 1 s
/// and reverts on exit." Over the real socket, with the delivery tail
/// proving the switch actually gates a banner: apply → the tail is silent
/// and the preview shows the quiet set; exit → the base set is back and
/// the next alert delivers.
#[tokio::test]
async fn mapped_focus_applies_within_one_second_and_reverts_on_exit() -> anyhow::Result<()> {
    let rig = rig_with("a1", rig_config()).await?;
    let mut app_pending: Vec<Value> = Vec::new();
    let mut app = app_client(&rig, &mut app_pending).await?;
    let (mut reporter, mut reporter_pending) = reporter_client(&rig).await?;

    // Entering: the filter intent performs `notifications.focus` — the
    // apply round trip (and with it the switched decision set) completes
    // well inside the plan's 1 s bound.
    let started = Instant::now();
    send_json(
        &mut app,
        &request(
            "f1",
            "notifications.focus",
            &json!({"mode": "work", "active": true}),
        ),
    )
    .await?;
    let applied = read_response(&mut app, &mut app_pending).await?;
    let elapsed = started.elapsed();
    assert_eq!(
        applied["kind"], "response",
        "the apply must succeed: {applied}"
    );
    assert_eq!(
        applied["result"]["preset"], "deep_work",
        "the mapped preset is the applied one (T1): {applied}"
    );
    assert_eq!(
        applied["result"]["quiet"], true,
        "a paused preset answers the quiet set honestly (A2): {applied}"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "A1: the mapped preset must apply within 1 s, took {elapsed:?}"
    );

    // The honest preview: the effective set is empty and the active
    // overlay rides the answer (INV-15 — the UI shows what will happen).
    send_json(
        &mut app,
        &request("p1", "notifications.policies", &json!({})),
    )
    .await?;
    let policies = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        policies["result"]["policies"].as_array().map(Vec::len),
        Some(0),
        "the paused preset empties the effective set: {policies}"
    );
    assert_eq!(
        policies["result"]["active_focus"]["mode"], "work",
        "the active overlay is reported (INV-15): {policies}"
    );

    // The real proof: a full attention rhythm produces no banner while
    // the preset gates the tail (T1 — the policy set is actually
    // switched, not just the preview).
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 402, T0).await?;
    send_json(
        &mut app,
        &request("p2", "notifications.policies", &json!({})),
    )
    .await?;
    let _marker = read_response(&mut app, &mut app_pending).await?;
    assert_no_event(&app_pending, "notify.deliver");
    assert_no_event(&app_pending, "inbox.changed");

    // Exiting: the focus deactivates (the intent's `deactivate`), the base
    // set comes back and the next alert delivers through the same tail.
    send_json(
        &mut app,
        &request(
            "f2",
            "notifications.focus",
            &json!({"mode": "work", "active": false}),
        ),
    )
    .await?;
    let reverted = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        reverted["kind"], "response",
        "the revert must succeed: {reverted}"
    );
    assert_eq!(
        reverted["result"]["active"], false,
        "the overlay cleared on exit (A1): {reverted}"
    );
    assert_eq!(
        reverted["result"]["quiet"], false,
        "the base set delivers again: {reverted}"
    );
    send_json(
        &mut app,
        &request("p3", "notifications.policies", &json!({})),
    )
    .await?;
    let policies = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        policies["result"]["policies"].as_array().map(Vec::len),
        Some(1),
        "the legacy global policy is back: {policies}"
    );
    assert!(
        policies["result"]["active_focus"].is_null(),
        "no overlay is reported after the exit: {policies}"
    );
    deliver_attention_banner(&rig, &mut reporter, &mut reporter_pending, 403, T0 + 10_000).await?;
    wait_event(&mut app, "notify.deliver", &mut app_pending).await?;

    Ok(())
}

/// M117 A2/T1 — an unmapped Focus mode is an honest no-op: the intent
/// performed with a mode the settings map does not name, the daemon keeps
/// the base set and answers so (never a fabricated state, INV-15).
#[tokio::test]
async fn unmapped_focus_mode_is_an_honest_no_op() -> anyhow::Result<()> {
    let rig = rig_with("unmapped", rig_config()).await?;
    let mut app_pending: Vec<Value> = Vec::new();
    let mut app = app_client(&rig, &mut app_pending).await?;

    send_json(
        &mut app,
        &request(
            "f1",
            "notifications.focus",
            &json!({"mode": "gaming", "active": true}),
        ),
    )
    .await?;
    let applied = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        applied["kind"], "response",
        "a no-op is not an error: {applied}"
    );
    assert!(
        applied["result"]["preset"].is_null(),
        "no preset was applied: {applied}"
    );
    assert_eq!(
        applied["result"]["active"], false,
        "nothing activated: {applied}"
    );
    assert_eq!(
        applied["result"]["quiet"], false,
        "the base set still delivers: {applied}"
    );

    send_json(
        &mut app,
        &request("p1", "notifications.policies", &json!({})),
    )
    .await?;
    let policies = read_response(&mut app, &mut app_pending).await?;
    assert!(
        policies["result"]["active_focus"].is_null(),
        "the preview shows no overlay: {policies}"
    );
    Ok(())
}

/// M117 T2 — a map entry that names a preset which does not exist is the
/// coded `E3003` rejection (the same write-seam honesty as the M114 sound
/// keys); the overlay stays clear.
#[tokio::test]
async fn missing_preset_reference_is_a_coded_rejection() -> anyhow::Result<()> {
    let mut cfg = rig_config();
    cfg.notifications
        .focus
        .map
        .insert("ghost".to_string(), "no_such_preset".to_string());
    let rig = rig_with("ghost", cfg).await?;
    let mut app_pending: Vec<Value> = Vec::new();
    let mut app = app_client(&rig, &mut app_pending).await?;

    send_json(
        &mut app,
        &request(
            "f1",
            "notifications.focus",
            &json!({"mode": "ghost", "active": true}),
        ),
    )
    .await?;
    let applied = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        applied["kind"], "error",
        "the broken map must reject: {applied}"
    );
    assert_eq!(
        applied["error"]["code"], 3003,
        "the coded invalid-config rejection: {applied}"
    );
    assert!(
        applied["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("no_such_preset")),
        "the message names the missing preset: {applied}"
    );

    send_json(
        &mut app,
        &request("p1", "notifications.policies", &json!({})),
    )
    .await?;
    let policies = read_response(&mut app, &mut app_pending).await?;
    assert!(
        policies["result"]["active_focus"].is_null(),
        "a rejected apply never leaves an overlay behind: {policies}"
    );
    Ok(())
}

/// M117 T2 — "Settings to map Focus modes to policy presets." The map
/// rides the `config.set` write seam (the full edited map, the M114
/// sound-map precedent): an unknown preset reference is the coded
/// `E3003`, an accepted edit applies live — the next apply with the new
/// mode answers the mapped preset.
#[tokio::test]
async fn focus_map_edit_rides_the_config_write_seam() -> anyhow::Result<()> {
    let rig = rig_with("map-edit", rig_config()).await?;
    let mut app_pending: Vec<Value> = Vec::new();
    let mut app = app_client(&rig, &mut app_pending).await?;

    // The rejection first: a map naming a preset that does not exist is
    // the coded E3003, exactly like the sound per-kind map (A2 honesty).
    send_json(
        &mut app,
        &request(
            "c1",
            "config.set",
            &json!({"focus_map": {"meeting": "no_such_preset"}}),
        ),
    )
    .await?;
    let rejected = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        rejected["kind"], "error",
        "the broken map must reject: {rejected}"
    );
    assert!(
        rejected["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("no_such_preset") && m.contains("E3003")),
        "the rejection names the missing preset and the code (the coded \
         E3003 through the config.set flattening, like every sibling \
         config validation): {rejected}"
    );

    // The accepted edit: the map applies live (no restart) and the new
    // mode applies its preset immediately.
    send_json(
        &mut app,
        &request(
            "c2",
            "config.set",
            &json!({"focus_map": {"work": "deep_work", "meeting": "deep_work"}}),
        ),
    )
    .await?;
    let changed = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        changed["kind"], "response",
        "the map edit must succeed: {changed}"
    );
    assert!(
        changed["result"]["changed"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|k| k == "notifications.focus.map")),
        "the changed-keys report names the map: {changed}"
    );

    send_json(
        &mut app,
        &request(
            "f1",
            "notifications.focus",
            &json!({"mode": "meeting", "active": true}),
        ),
    )
    .await?;
    let applied = read_response(&mut app, &mut app_pending).await?;
    assert_eq!(
        applied["result"]["preset"], "deep_work",
        "the new mapping is live (T2): {applied}"
    );
    Ok(())
}
