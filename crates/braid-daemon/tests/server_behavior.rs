//! M0 server-level regression tests, pinned by the "Tests that must exist
//! when M0 is done" list in `docs/milestones/M0.md`:
//! - bounded codec: a > 1 MiB line is refused without allocating and the
//!   connection stays usable (H-007)
//! - malformed JSON yields an error reply and the connection stays open
//!   (H-020)
//! - broadcast `Lagged` does not terminate the subscriber loop (H-018)
//! - commands only reach the matching browser subscriber (H-019)
//! - `build_dashboard` runs its heavy work outside the state lock — a slow
//!   scanner proves `sync_tabs` stays fast meanwhile (H-026)
//! - pruning keeps the per-tab maps bounded (H-021) and a title change does
//!   not re-notify within the same turn (H-071)
//! - peer-credential check refuses foreign uids (H-003, same-uid path).

use braid_daemon::{Daemon, DaemonState, RegistryHandle, TabKey, process_sync_tabs};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m0-server-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// M10: servers are built from the daemon bundle; tests hold the registry
/// handle instead of a shared state lock.
async fn daemon_with(push_tx: broadcast::Sender<String>) -> anyhow::Result<Daemon> {
    Daemon::start(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
    )
    .await
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn send_line(reader: &mut BufReader<UnixStream>, line: &str) -> anyhow::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(line.as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn read_line(reader: &mut BufReader<UnixStream>) -> anyhow::Result<String> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(line)
}

/// M0 H-007 + H-020: an over-long line gets a typed error reply and the same
/// connection still answers a valid request afterwards; malformed JSON also
/// answers with an error and does not close the connection.
#[tokio::test]
async fn bounded_line_and_error_replies_keep_connection_usable() -> anyhow::Result<()> {
    let daemon = daemon_with(broadcast::channel(4).0).await?;
    let sock = spawn_server("bounded", daemon.registry.clone())?;
    let mut reader = connect(&sock).await?;

    // Over-long line (1 MiB + 2 bytes) → E1001 error reply, connection alive.
    let oversized = format!("\"x{}\"", "x".repeat(1024 * 1024));
    send_line(&mut reader, &oversized).await?;
    let reply = read_line(&mut reader).await?;
    assert!(reply.contains("\"type\":\"error\""), "got: {reply}");
    assert!(reply.contains("1001"), "got: {reply}");

    // Malformed JSON → E1002 reply, connection still open (H-020).
    send_line(&mut reader, "this is not json").await?;
    let reply = read_line(&mut reader).await?;
    assert!(reply.contains("\"type\":\"error\""), "got: {reply}");
    assert!(reply.contains("1002"), "got: {reply}");

    // The same connection still serves a valid request.
    send_line(&mut reader, r#"{"type":"get_dashboard"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("\"projects\""),
        "dashboard must answer on the same connection: {reply}"
    );
    Ok(())
}

/// M0 H-019: a focus push is routed only to the subscriber that declared the
/// matching browser.
#[tokio::test]
async fn focus_pushes_reach_only_the_matching_browser_subscriber() -> anyhow::Result<()> {
    let daemon = daemon_with(broadcast::channel(8).0).await?;
    let sock = spawn_server("routing", daemon.registry.clone())?;

    let mut brave = connect(&sock).await?;
    send_line(&mut brave, r#"{"type":"subscribe_host","browser":"brave"}"#).await?;
    let cfg = read_line(&mut brave).await?;
    assert!(cfg.contains("sync_config"), "config broadcast first: {cfg}");

    // Other subscribers join afterwards.
    let mut chrome = connect(&sock).await?;
    send_line(
        &mut chrome,
        r#"{"type":"subscribe_host","browser":"chrome"}"#,
    )
    .await?;
    let _cfg2 = read_line(&mut chrome).await?;

    // Give the subscriptions a beat to register.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Trigger a focus command for a brave tab (push carries browser=brave).
    // M10: the focus effect flows registry actor → effects executor → push.
    daemon
        .registry
        .focus_tab(
            TabContextPayload {
                browser: "brave".into(),
                window_id: 3,
                tab_id: 9,
                opener_tab_id: None,
                incognito: false,
                url: "https://chat.z.ai".into(),
                title: "t".into(),
                context_snippet: String::new(),
                status: AgentStatus::Idle,
                is_focused: false,
                window_bounds: None,
                updated_at_ms: 1,
                adapter_health: None,
                task: None,
                tty: None,
                branch: None,
                conversation_id: None,
                remote_host: None,
            },
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await;

    // Brave receives the browser_command; chrome must not.
    let brave_line = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut brave))
        .await
        .map_err(|e| anyhow::anyhow!("brave subscriber must receive the command: {e}"))??;
    assert!(brave_line.contains("browser_command"), "got: {brave_line}");
    assert!(
        brave_line.contains("\"browser\":\"brave\""),
        "H-019 carries target: {brave_line}"
    );
    let chrome_silent =
        tokio::time::timeout(Duration::from_millis(300), read_line(&mut chrome)).await;
    assert!(
        chrome_silent.is_err(),
        "chrome subscriber must NOT receive brave commands"
    );
    Ok(())
}

/// M0 H-018: broadcast lag must not terminate the subscription.
#[tokio::test]
async fn lagged_subscriber_keeps_receiving() -> anyhow::Result<()> {
    // A tiny channel makes Lagged reachable with a burst.
    let (tx, _) = broadcast::channel::<String>(1);
    let daemon = daemon_with(tx.clone()).await?;
    let sock = spawn_server("lagged", daemon.registry.clone())?;
    let mut reader = connect(&sock).await?;
    send_line(
        &mut reader,
        r#"{"type":"subscribe_host","browser":"brave"}"#,
    )
    .await?;
    let _cfg = read_line(&mut reader).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Burst far beyond the capacity: every subscriber must lag and recover.
    for i in 0..12u64 {
        let cmd = serde_json::json!({
            "type": "browser_command",
            "browser": "chrome",
            "commands": [{"action": "focus_tab", "window_id": i, "tab_id": i}]
        });
        tx.send(cmd.to_string())?;
    }

    // The subscriber loop must still be alive: a targeted brave push arrives
    // after the lag instead of the connection having died silently.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let cmd = serde_json::json!({
        "type": "browser_command",
        "browser": "brave",
        "commands": [{"action": "focus_tab", "window_id": 1, "tab_id": 2}]
    });
    tx.send(cmd.to_string())?;
    let line = tokio::time::timeout(Duration::from_millis(2_000), read_line(&mut reader))
        .await
        .map_err(|e| anyhow::anyhow!("H-018: subscriber must survive the lag burst: {e}"))??;
    assert!(line.contains("browser_command"), "got: {line}");
    Ok(())
}

/// M0 H-003: the peer-credential check accepts same-uid clients (this test
/// process) and the refusal path is a foreign uid, which the helper itself
/// pins.
#[tokio::test]
async fn same_uid_peer_connections_are_accepted() -> anyhow::Result<()> {
    assert!(
        braid_platform::unix::peer_uid_is_self(braid_platform::unix::process_uid()),
        "same uid must pass the H-003 peer check"
    );
    let daemon = daemon_with(broadcast::channel(4).0).await?;
    let sock = spawn_server("peer", daemon.registry.clone())?;
    let mut reader = connect(&sock).await?;
    send_line(&mut reader, r#"{"type":"get_dashboard"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("\"projects\""),
        "same-uid client served: {reply}"
    );
    Ok(())
}

/// M0 H-026: dashboard assembly runs off the state write lock — a slow
/// scanner (150 ms) must not delay a concurrent `sync_tabs` beyond 10 ms.
#[tokio::test]
async fn sync_tabs_latency_stays_low_while_dashboard_scans_slowly() -> anyhow::Result<()> {
    let dir = temp_dir("slowscan")?;
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(4);
    let daemon = Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await?;
    // The H-026 test seam: an artificially slow scanner holding no locks.
    daemon.registry.set_scanner(Arc::new(|_root, _pins, _auto| {
        std::thread::sleep(Duration::from_millis(150));
        Ok(Vec::new())
    }));

    let registry = daemon.registry.clone();
    let dashboard = tokio::spawn(async move { braid_daemon::dashboard_offlock(&registry).await });
    // Wait until the dashboard is inside its slow scan.
    tokio::time::sleep(Duration::from_millis(40)).await;

    // M10: `sync_tabs` flows through the registry actor; the slow scan runs
    // in `spawn_blocking` and must never hold the actor's state.
    let started = Instant::now();
    let tab = TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: 1,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: "t".into(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };
    daemon
        .registry
        .sync_tabs(
            vec![tab],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(10),
        "M0 H-026: sync_tabs took {elapsed:?} while the dashboard was scanning (must be < 10 ms)"
    );
    dashboard
        .await
        .map_err(|e| anyhow::anyhow!("join: {e}"))??;
    Ok(())
}

/// M0 H-021: maps stay bounded across many open/close cycles.
#[tokio::test]
async fn pruning_keeps_maps_bounded() -> anyhow::Result<()> {
    let fake = FakePlatform::new();
    let (push_tx, _) = broadcast::channel(4);
    // Empty repository root: this is a pure state-machine bound check and
    // must not scan the host's real repositories on every sync.
    let mut config = BraidConfig::default();
    let empty = std::env::temp_dir().join(format!("braid-h021-empty-repos-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&empty);
    config.repos.root_dir = empty.to_string_lossy().into_owned();
    let mut st = DaemonState::new(config, push_tx, fake.handles());
    fake.clock.set_millis(1_000_000);

    for cycle in 0..10_000u64 {
        fake.clock.set_millis(1_000_000 + cycle);
        let tab = TabContextPayload {
            browser: "brave".into(),
            window_id: i64::try_from(cycle % 13).unwrap_or(0),
            tab_id: i64::try_from(cycle % 17).unwrap_or(0),
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.z.ai".into(),
            title: format!("turn {cycle}"),
            context_snippet: String::new(),
            status: if cycle % 3 == 0 {
                AgentStatus::NeedsAttention
            } else {
                AgentStatus::Idle
            },
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 1_000_000 + cycle,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        };
        process_sync_tabs(&mut st, vec![tab], braid_daemon::session::DEFAULT_PROFILE);
        // Fast-forward the clock past the TTL every 500 cycles so eviction
        // actually engages.
        if cycle % 500 == 499 {
            fake.clock.set_millis(1_000_000 + cycle + 200_000);
        }
    }
    assert!(
        st.alert_dedup.len() <= 4_096,
        "H-021/M13: dedup cache unbounded: {}",
        st.alert_dedup.len()
    );
    assert!(
        st.bindings.len() <= 1_024,
        "H-021/M13: binding cache unbounded: {}",
        st.bindings.len()
    );
    assert!(
        st.tabs.len() <= 505,
        "H-021: tabs map must be pruned to the TTL window: {}",
        st.tabs.len()
    );
    assert!(
        st.sessions.len() <= 1_024,
        "H-021/M13: session cache must be pruned with its tabs: {}",
        st.sessions.len()
    );
    Ok(())
}

/// M0 H-071: a title change inside the same turn must not re-notify.
#[tokio::test]
async fn title_change_does_not_renotify_within_same_turn() -> anyhow::Result<()> {
    let fake = FakePlatform::new();
    let handles = fake.handles();
    fake.clock.set_millis(5_000_000);
    let now = handles.clock.now_millis();
    let (push_tx, _) = broadcast::channel(8);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, handles);

    let mk = |title: &str, status: AgentStatus| TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: 5,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: title.into(),
        context_snippet: String::new(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };

    // Confirm a working window (pretend min_working_ms elapsed).
    process_sync_tabs(
        &mut st,
        vec![mk("v1", AgentStatus::Working)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let session_key = TabKey::new("brave", 1, 5, st.browser_epoch("brave"));
    if let Some(session) = st.sessions.edit(&session_key)
        && let Some(ts) = session.working_since_ms
    {
        session.working_since_ms =
            Some(ts.saturating_sub(st.config.notifications.min_working_ms + 1));
    }
    process_sync_tabs(
        &mut st,
        vec![mk("v1", AgentStatus::Working)],
        braid_daemon::session::DEFAULT_PROFILE,
    );

    // Turn completes: exactly one alert.
    process_sync_tabs(
        &mut st,
        vec![mk("done", AgentStatus::Idle)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(fake.notifier.recorded().len(), 1, "one TurnComplete");

    // Same turn, different title: no second alert (H-071).
    process_sync_tabs(
        &mut st,
        vec![mk("done — new title", AgentStatus::Idle)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![mk("done — yet another", AgentStatus::Idle)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        fake.notifier.recorded().len(),
        1,
        "H-071: title change must not re-notify within the same turn"
    );

    // A new confirmed working window re-arms the alert.
    process_sync_tabs(
        &mut st,
        vec![mk("v2", AgentStatus::Working)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let session_key = TabKey::new("brave", 1, 5, st.browser_epoch("brave"));
    if let Some(session) = st.sessions.edit(&session_key)
        && let Some(ts) = session.working_since_ms
    {
        session.working_since_ms =
            Some(ts.saturating_sub(st.config.notifications.min_working_ms + 1));
    }
    process_sync_tabs(
        &mut st,
        vec![mk("v2", AgentStatus::Working)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![mk("v2 done", AgentStatus::Idle)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        fake.notifier.recorded().len(),
        2,
        "the next confirmed turn alerts again"
    );
    Ok(())
}

/// The std (blocking) framing used by `braid-host` still interops with the
/// daemon line protocol (sanity for the H-062 plumbing).
#[test]
fn std_host_frame_roundtrip_in_process() -> anyhow::Result<()> {
    let payload = r#"{"type":"sync_tabs","browser":"brave","tabs":[]}"#;
    let mut buf: Vec<u8> = Vec::new();
    braid_host::write_frame(&mut buf, payload)?;
    assert!(buf.len() > payload.len());
    let mut cursor = &buf[..];
    let read_back = braid_host::read_frame(&mut cursor)?
        .ok_or_else(|| anyhow::anyhow!("frame must be present"))?;
    assert_eq!(read_back, payload);
    Ok(())
}
