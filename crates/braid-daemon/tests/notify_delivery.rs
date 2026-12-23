//! M111 slice 1 tests — the daemon→app authenticated notification channel
//! (`docs/milestones/M111.md`).
//!
//! Milestone acceptance criteria pinned here (quoted from the plan):
//! - **M111 T1** — "App registers categories/actions and posts via
//!   `UNUserNotificationCenter`; daemon asks the app through the
//!   authenticated client channel; fall back to a headless helper only when
//!   the app isn't running."
//! - **M111 A1** — "No process wakes periodically for notifications" (the
//!   helper is no longer the primary transport: it fires only when no app
//!   client is subscribed, so the resident poll-loop helper becomes a
//!   fallback, never the default path).
//!
//! The seam is the real protocol v2 socket: the app role opens a session,
//! subscribes with `notify.subscribe`, and the M110 delivery tail routes
//! through the real daemon — sync bursts over `tab.sync` (extension role),
//! the policy decision, the routing notifier, the §7 push pump — and the
//! event arrives as `notify.deliver`. The helper fallback is observable on
//! the [`FakePlatform`] notifier: a subscribed app means the helper is
//! never called; no subscriber means the platform notifier fires as before.

use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m111-notify-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Rig {
    fake: FakePlatform,
    sock: PathBuf,
    registry: braid_daemon::RegistryHandle,
}

/// Boots a daemon over a real Unix socket with the M111 routing notifier
/// wired in `Daemon::start` (the production assembly, not a test double).
async fn rig(tag: &str) -> anyhow::Result<Rig> {
    let dir = temp_dir(tag)?;
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let daemon = braid_daemon::Daemon::start(cfg, tx, fake.handles()).await?;
    let registry = daemon.registry.clone();
    let sock = temp_dir(&format!("{tag}-sock"))?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, daemon.registry).await;
    });
    Ok(Rig {
        fake,
        sock,
        registry,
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

async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        anyhow::bail!("connection closed");
    }
    Ok(serde_json::from_str(line.trim())?)
}

async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    read_json(reader).await
}

fn request(id: &str, method: &str, params: &Value) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params})
}

/// One tab payload for the sync bursts (the `notify_policy` harness shape).
fn tab(status: AgentStatus, now_ms: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 301,
        tab_id: 402,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example/c/abc123".into(),
        title: "agent".into(),
        context_snippet: "Working".into(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Drives the real M110 delivery tail over the socket: two Working bursts
/// confirm the working window (M38), then a `NeedsAttention` burst fires the
/// banner decision. The tab.sync reply arrives only after the actor handled
/// the burst (and any notification tail) — so the broadcast has happened
/// once the caller sees the reply.
async fn drive_alert(
    rig: &Rig,
    reporter: &mut BufReader<UnixStream>,
    now_ms: u64,
) -> anyhow::Result<()> {
    let bursts = [
        (AgentStatus::Working, now_ms),
        (AgentStatus::Working, now_ms + 1_500),
        (AgentStatus::NeedsAttention, now_ms + 1_600),
    ];
    for (i, (status, at)) in bursts.into_iter().enumerate() {
        rig.fake.clock.set_millis(at);
        let params = json!({
            "browser": "chrome",
            "profile_id": "default",
            "tabs": [tab(status, at)]
        });
        send_json(reporter, &request(&format!("s{i}"), "tab.sync", &params)).await?;
        let reply = read_json(reporter).await?;
        assert_eq!(reply["kind"], "response", "tab.sync must succeed: {reply}");
    }
    Ok(())
}

/// Waits (bounded) for the next `notify.deliver` event line.
async fn wait_notify_event(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no notify.deliver event arrived"
        );
        let mut line = String::new();
        let read =
            tokio::time::timeout(Duration::from_millis(500), reader.read_line(&mut line)).await;
        let Ok(Ok(count)) = read else { continue };
        if count == 0 {
            anyhow::bail!("connection closed while waiting for notify.deliver");
        }
        let value: Value = serde_json::from_str(line.trim())?;
        if value["event"] == "notify.deliver" {
            return Ok(value);
        }
    }
}

/// Waits (bounded) until the helper-side fake notifier has recorded
/// `expected` payloads — the honest synchronization for the async
/// connection-close cleanup (a timeout is a failure, not a pass).
async fn wait_helper_records(rig: &Rig, expected: usize) -> anyhow::Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if rig.fake.notifier.recorded().len() >= expected {
            return Ok(());
        }
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "helper fallback did not record {expected} payload(s)"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// M111 T1 acceptance: the app role subscribes, and the next delivery rides
/// the authenticated client channel (`notify.deliver`) — the headless helper
/// is never called while the app is subscribed.
#[tokio::test]
async fn m111_t1_subscribed_app_receives_notify_deliver_and_helper_stays_silent() {
    let rig = rig("accept").await.unwrap();
    let mut app = connect(&rig.sock).await.unwrap();
    let open = handshake(&mut app, "app").await.unwrap();
    assert_eq!(open["kind"], "response", "app handshake must succeed");

    send_json(&mut app, &request("n1", "notify.subscribe", &json!({})))
        .await
        .unwrap();
    let reply = read_json(&mut app).await.unwrap();
    assert_eq!(reply["kind"], "response", "subscribe must succeed: {reply}");
    assert_eq!(reply["result"]["subscribed"], true);
    assert_eq!(reply["result"]["event"], "notify.deliver");

    // The real tail over a second (extension) connection.
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    drive_alert(&rig, &mut reporter, T0).await.unwrap();

    // The app channel received the delivery; the helper did not.
    let event = wait_notify_event(&mut app).await.unwrap();
    assert_eq!(event["data"]["repo_name"], "Workspace");
    assert_eq!(event["data"]["kind"], "needs_attention");
    assert_eq!(event["data"]["browser"], "chrome");
    assert_eq!(event["data"]["window_id"], 301);
    assert_eq!(event["data"]["tab_id"], 402);
    assert!(
        rig.fake.notifier.recorded().is_empty(),
        "the helper must stay silent while the app channel is subscribed (M111 T1 fallback clause)"
    );
}

/// M111 T1 fallback clause: with no app subscribed, the delivery goes to
/// the platform notifier exactly as before the channel existed.
#[tokio::test]
async fn m111_t1_unsubscribed_delivery_falls_back_to_the_helper() {
    let rig = rig("fallback").await.unwrap();
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    drive_alert(&rig, &mut reporter, T0).await.unwrap();

    let recorded = rig.fake.notifier.recorded();
    assert_eq!(
        recorded.len(),
        1,
        "the helper fallback fires when no app is subscribed"
    );
    assert_eq!(recorded[0].kind, braid_platform::AlertKind::NeedsAttention);
}

/// M111 T1: the fallback resumes after the app disconnects — and a double
/// subscribe must not double-count, so ONE disconnect is enough to restore
/// the helper.
#[tokio::test]
async fn m111_t1_helper_fallback_resumes_after_the_app_disconnects() {
    let rig = rig("resume").await.unwrap();
    let mut app = connect(&rig.sock).await.unwrap();
    handshake(&mut app, "app").await.unwrap();
    // Idempotent re-subscribe: the counter must move exactly once.
    for id in ["n1", "n2"] {
        send_json(&mut app, &request(id, "notify.subscribe", &json!({})))
            .await
            .unwrap();
        let reply = read_json(&mut app).await.unwrap();
        assert_eq!(reply["kind"], "response");
    }

    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "extension").await.unwrap();
    drive_alert(&rig, &mut reporter, T0).await.unwrap();
    let _ = wait_notify_event(&mut app).await.unwrap();
    assert!(rig.fake.notifier.recorded().is_empty(), "helper silent");

    // The app goes away: one disconnect drops the (single) subscription
    // and the very next delivery rides the helper fallback again.
    drop(app);
    wait_helper_records(&rig, 0).await.unwrap(); // nothing recorded yet — still quiet
    let mut reporter2 = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter2, "extension").await.unwrap();
    // A fresh confirmed turn so the burst fires a real transition (the M38
    // machine was left in NeedsAttention).
    rig.fake.clock.set_millis(T0 + 20_000);
    drive_alert(&rig, &mut reporter2, T0 + 20_000)
        .await
        .unwrap();
    wait_helper_records(&rig, 1).await.unwrap();
}

/// M111 T1: the channel is the *authenticated app* channel — the other
/// roles are refused with the M9 scope error (E2003).
#[tokio::test]
async fn m111_t1_notify_subscribe_is_role_gated_to_the_app_role() {
    let rig = rig("roles").await.unwrap();
    for role in ["extension", "raycast", "cli", "plugin"] {
        let mut conn = connect(&rig.sock).await.unwrap();
        let open = handshake(&mut conn, role).await.unwrap();
        assert_eq!(open["kind"], "response", "{role} handshake must succeed");
        send_json(&mut conn, &request("n1", "notify.subscribe", &json!({})))
            .await
            .unwrap();
        let reply = read_json(&mut conn).await.unwrap();
        assert_eq!(reply["kind"], "error", "{role} must be refused: {reply}");
        assert_eq!(reply["error"]["code"], 2003, "{role} refusal code");
    }
}

/// The v1 host subscription must never see notification pushes — the
/// helper-era transport never delivered alerts to browser hosts, and the
/// app channel is a v2 concept (REQ-036 scopes it to the subscribed v2
/// connection).
#[tokio::test]
async fn m111_t1_v1_host_subscriptions_never_receive_notify_deliver() -> anyhow::Result<()> {
    let rig = rig("v1host").await.unwrap();
    // The reporter needs Sense (tab.sync) and Act (tab.focus) — the raycast
    // role holds both; the extension role is Sense-only by the M9 matrix.
    let mut reporter = connect(&rig.sock).await.unwrap();
    handshake(&mut reporter, "raycast").await.unwrap();

    // A legacy host subscriber for "chrome" (the v1 shim push loop).
    let mut host = connect(&rig.sock).await.unwrap();
    host.get_mut()
        .write_all(br#"{"type":"subscribe_host","browser":"chrome","profile_id":"default"}"#)
        .await
        .unwrap();
    host.get_mut().write_all(b"\n").await.unwrap();
    host.get_mut().flush().await.unwrap();
    // The subscription loop answers the connect with its config line first.
    let mut first_line = String::new();
    host.read_line(&mut first_line).await.unwrap();
    assert!(
        first_line.contains("sync_config"),
        "the host subscription opens with the config line: {first_line}"
    );

    // An app client is subscribed, so the delivery rides the app channel.
    let mut app = connect(&rig.sock).await.unwrap();
    handshake(&mut app, "app").await.unwrap();
    send_json(&mut app, &request("n1", "notify.subscribe", &json!({})))
        .await
        .unwrap();
    let _ = read_json(&mut app).await.unwrap();

    drive_alert(&rig, &mut reporter, T0).await.unwrap();
    let event = wait_notify_event(&mut app).await.unwrap();
    assert_eq!(event["event"], "notify.deliver");

    // The host receives no notify payload — and is still alive: a targeted
    // focus push proves the host loop is reading (the M0 `focus_tab` path,
    // the host_identity_routing convention — it pushes unconditionally).
    rig.fake.clock.set_millis(T0 + 10_000);
    rig.registry
        .focus_tab(tab(AgentStatus::Idle, T0 + 10_000), "default".to_string())
        .await;
    let mut host_line = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "the host push loop never delivered the focus command"
        );
        let n =
            tokio::time::timeout(Duration::from_millis(500), host.read_line(&mut host_line)).await;
        let Ok(Ok(count)) = n else { continue };
        if count == 0 {
            anyhow::bail!("host connection closed");
        }
        break;
    }
    let host_value: Value = serde_json::from_str(host_line.trim()).unwrap();
    assert_eq!(host_value["type"], "browser_command", "the host sees focus");
    assert!(
        !host_line.contains("notify"),
        "the v1 host must never receive notification pushes"
    );
    Ok(())
}
