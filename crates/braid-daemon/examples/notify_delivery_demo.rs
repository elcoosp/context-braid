//! The M111 notification-delivery channel demo (`docs/milestones/M111.md`
//! T1): a daemon boots over a real Unix socket, the native-app role
//! subscribes with `notify.subscribe`, the M110 delivery tail fires through
//! a sync burst and the `notify.deliver` event arrives on the app channel —
//! while the helper-side fake notifier stays silent. A second delivery
//! after the app disconnects shows the honest fallback: the platform
//! notifier (the macOS helper / headless one-shot launch) fires again.
//!
//! Run with `cargo run -p braid-daemon --example notify_delivery_demo`.

use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// 2026-12-13T10:30:00Z (the `notify_policy` harness epoch).
const T0: u64 = 1_797_157_800_000;

/// One tab payload for the sync burst (the `notify_policy` harness shape).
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

/// Reads one JSON line off the socket.
async fn read_line(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        anyhow::bail!("connection closed");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// Sends one JSON line to the socket.
async fn send_json(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

/// Opens a v2 session for `role` and answers the handshake.
async fn handshake(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2, "id": "h", "kind": "request", "method": "session.open",
            "params": {"role": role, "accept": ["v2"]}
        }),
    )
    .await?;
    read_line(reader).await
}

/// Drives the real M110 tail: two Working bursts confirm the window, then a
/// `NeedsAttention` burst fires the banner decision.
async fn drive_alert(
    fake: &FakePlatform,
    reporter: &mut BufReader<UnixStream>,
    now_ms: u64,
) -> anyhow::Result<()> {
    let bursts = [
        (AgentStatus::Working, now_ms),
        (AgentStatus::Working, now_ms + 1_500),
        (AgentStatus::NeedsAttention, now_ms + 1_600),
    ];
    for (i, (status, at)) in bursts.into_iter().enumerate() {
        fake.clock.set_millis(at);
        send_json(
            reporter,
            &json!({
                "v": 2, "id": format!("s{i}"), "kind": "request", "method": "tab.sync",
                "params": {"browser": "chrome", "profile_id": "default",
                           "tabs": [tab(status, at)]}
            }),
        )
        .await?;
        let reply = read_line(reporter).await?;
        anyhow::ensure!(reply["kind"] == "response", "tab.sync failed: {reply}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m111-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;

    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (tx, _) = tokio::sync::broadcast::channel(64);
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let registry = braid_daemon::Daemon::start(cfg, tx, fake.handles())
        .await?
        .registry;
    let sock: PathBuf = dir.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });

    // The native app connects and subscribes to the delivery channel.
    let mut app = BufReader::new(UnixStream::connect(&sock).await?);
    let open = handshake(&mut app, "app").await?;
    println!("app handshake: {}", open["result"]["protocol"]);
    send_json(
        &mut app,
        &json!({"v": 2, "id": "n", "kind": "request", "method": "notify.subscribe", "params": {}}),
    )
    .await?;
    let sub = read_line(&mut app).await?;
    println!(
        "notify.subscribe -> subscribed={}, event={}",
        sub["result"]["subscribed"], sub["result"]["event"]
    );

    // The extension reports the session; the banner decision fires.
    let mut reporter = BufReader::new(UnixStream::connect(&sock).await?);
    handshake(&mut reporter, "extension").await?;
    drive_alert(&fake, &mut reporter, T0).await?;

    let mut line = String::new();
    let n = tokio::time::timeout(std::time::Duration::from_secs(5), app.read_line(&mut line))
        .await
        .map_err(|_| anyhow::anyhow!("no notify.deliver event arrived"))?;
    anyhow::ensure!(n? > 0, "app connection closed");
    let event: Value = serde_json::from_str(line.trim())?;
    println!(
        "app channel received: event={} repo={} kind={} browser={}",
        event["event"], event["data"]["repo_name"], event["data"]["kind"], event["data"]["browser"]
    );
    println!(
        "helper-side deliveries while subscribed: {} (M111 T1: the channel carries it)",
        fake.notifier.recorded().len()
    );

    // The app goes away; the very next delivery rides the helper fallback.
    drop(app);
    let mut reporter2 = BufReader::new(UnixStream::connect(&sock).await?);
    handshake(&mut reporter2, "extension").await?;
    fake.clock.set_millis(T0 + 20_000);
    drive_alert(&fake, &mut reporter2, T0 + 20_000).await?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while fake.notifier.recorded().is_empty() {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "the helper fallback never fired after the app left"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    println!(
        "after the app disconnected, the platform notifier fired {} delivery (M111 T1 fallback clause)",
        fake.notifier.recorded().len()
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
