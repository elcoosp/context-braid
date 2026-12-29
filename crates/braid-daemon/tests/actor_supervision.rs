//! M10 actor-architecture tests — supervised actors, graceful shutdown and
//! the off-actor load behaviour (`docs/milestones/M10.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M10 A1** — "No handler holds a lock across `.await` or blocking calls
//!   (enforced with `clippy::await_holding_lock` + custom test)." The custom
//!   test pins the stronger M10 architecture: the daemon has *no shared
//!   state lock at all* — `DaemonState` is owned by the registry actor, so
//!   the lock-across-await hazard cannot exist (see `no_shared_state_lock…`).
//! - **M10 A2** — "Killing any single actor task results in automatic
//!   restart without dropping client connections." (see
//!   `killing_the_registry_actor_restarts_it…`)
//! - **M10 A3** — "Under a synthetic load of 50 `sync_tabs`/s and 10
//!   dashboard reads/s, p99 `sync_tabs` ack latency < 10 ms." (see
//!   `sync_tabs_ack_p99_stays_under_ten_milliseconds…`)
//! - **M10 T3** — "Add graceful shutdown on SIGTERM/SIGINT (drain, persist,
//!   remove socket) and a watchdog heartbeat." (see `graceful_shutdown…`)

use braid_daemon::{Daemon, server::serve_with_shutdown};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m10-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn daemon_with(tag: &str) -> anyhow::Result<Daemon> {
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = temp_dir(tag)?.to_string_lossy().into_owned();
    let (tx, _) = broadcast::channel(64);
    Daemon::start(cfg, tx, FakePlatform::new().handles()).await
}

fn spawn_serving(tag: &str, daemon: &Daemon) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(async move {
        let _ = serve_with_shutdown(
            listener,
            registry,
            shutdown,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });
    Ok(sock)
}

async fn connect_v2(sock: &std::path::Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn send(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: serde_json::Value,
) -> anyhow::Result<()> {
    let env = serde_json::json!({
        "v": 2, "id": id, "kind": "request", "method": method, "params": params,
    });
    let stream = reader.get_mut();
    stream.write_all(env.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<serde_json::Value> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// M10 A1: the daemon has no shared state lock — `DaemonState` is private to
/// the registry actor, so "no handler holds a lock across `.await`" holds
/// architecturally. The custom test scans the crate source for the removed
/// `Arc<RwLock<DaemonState>>` pattern (the pre-M10 sharing seam) and for
/// `todo!`/`unimplemented!` scaffolding.
#[test]
fn no_shared_state_lock_remains_in_daemon_sources() -> anyhow::Result<()> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut scanned = 0;
    for entry in std::fs::read_dir(&src)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            for inner in std::fs::read_dir(&path)? {
                let inner = inner?;
                if inner.path().extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(inner.path())?;
                    scanned += 1;
                    assert!(
                        !text.contains("RwLock<DaemonState>"),
                        "shared daemon-state lock must not return: {}",
                        inner.path().display()
                    );
                    assert!(
                        !text.contains("todo!") && !text.contains("unimplemented!"),
                        "actor refactor must ship without scaffolding: {}",
                        inner.path().display()
                    );
                }
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path)?;
            scanned += 1;
            assert!(
                !text.contains("RwLock<DaemonState>"),
                "shared daemon-state lock must not return: {}",
                path.display()
            );
        }
    }
    assert!(
        scanned >= 10,
        "expected to scan the whole crate, got {scanned}"
    );
    Ok(())
}

/// M10 A2 + T1: killing the registry actor task mid-connection restarts it
/// (supervisor restart with backoff, health visible on the watch channel)
/// and the already-open client connection keeps working without a reconnect.
#[tokio::test]
async fn killing_the_registry_actor_restarts_it_without_dropping_connections() -> anyhow::Result<()>
{
    let daemon = daemon_with("kill-registry").await?;
    let sock = spawn_serving("kill-registry-sock", &daemon)?;

    let mut reader = connect_v2(&sock).await?;
    send(
        &mut reader,
        "h0",
        "session.open",
        serde_json::json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    let caps = read_json(&mut reader).await?;
    assert_eq!(caps["kind"], "response", "handshake before the kill");

    let health = daemon.actors.registry.health();
    daemon.actors.registry.kill().await;

    // The supervisor must report the crash and the restart.
    let mut saw_restart = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        match *health.borrow() {
            braid_daemon::ActorHealth::Restarting { .. } => {
                saw_restart = true;
                break;
            }
            braid_daemon::ActorHealth::Escalated | braid_daemon::ActorHealth::Stopped => {
                anyhow::bail!("actor must restart, health is {:?}", health.borrow())
            }
            _ => {}
        }
    }
    assert!(
        saw_restart,
        "supervisor must report a restart after the kill"
    );

    // The same connection keeps working after the restart.
    send(&mut reader, "p1", "session.ping", serde_json::json!({})).await?;
    let ping = read_json(&mut reader).await?;
    assert_eq!(
        ping["kind"], "response",
        "post-restart request on the surviving connection: {ping}"
    );
    send(&mut reader, "p2", "dashboard.get", serde_json::json!({})).await?;
    let dash = read_json(&mut reader).await?;
    assert_eq!(dash["kind"], "response", "dashboard serves after restart");
    Ok(())
}

/// M10 T3: graceful shutdown drains (stops accepting), persists the
/// configuration and removes the socket file.
#[tokio::test]
async fn graceful_shutdown_drains_persists_and_removes_socket() -> anyhow::Result<()> {
    let dir = temp_dir("shutdown")?;
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let cfg_path = dir.join("config.toml");
    let (tx, _) = broadcast::channel(16);
    let mut daemon = Daemon::with_config_path(
        cfg,
        tx,
        FakePlatform::new().handles(),
        Some(cfg_path.clone()),
    )
    .await?;
    let sock = dir.join("braid.sock");
    daemon.with_socket_path(sock.clone());
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(async move {
        let _ = serve_with_shutdown(
            listener,
            registry,
            shutdown,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });

    // A client session survives until the shutdown completes.
    let mut reader = connect_v2(&sock).await?;
    send(
        &mut reader,
        "h0",
        "session.open",
        serde_json::json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    let _ = read_json(&mut reader).await?;

    daemon.shutdown().await?;

    assert!(cfg_path.exists(), "shutdown must persist the configuration");
    assert!(!sock.exists(), "shutdown must remove the socket file (T3)");
    assert!(
        UnixStream::connect(&sock).await.is_err(),
        "the socket is gone; new connections must fail"
    );
    Ok(())
}

/// M10 A3: under a synthetic load of 50 `sync_tabs`/s and 10 concurrent
/// dashboard reads/s the p99 `sync_tabs` ack latency stays under 10 ms.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sync_tabs_ack_p99_stays_under_ten_milliseconds_under_load() -> anyhow::Result<()> {
    let daemon = daemon_with("load").await?;
    let sock = spawn_serving("load-sock", &daemon)?;

    let sync_client = connect_v2(&sock).await?;
    let dash_client = connect_v2(&sock).await?;
    let sync_task = tokio::spawn(load_loop(sync_client, 20, 50, true));
    let dash_task = tokio::spawn(load_loop(dash_client, 10, 100, false));
    let (sync_latencies, dash_result) = tokio::join!(sync_task, dash_task);
    dash_result??;
    let latencies = sync_latencies??;
    assert!(
        latencies.len() >= 40,
        "the load loop must sample enough acks, got {}",
        latencies.len()
    );
    let mut sorted = latencies;
    sorted.sort();
    // Integer p99: index into the sorted sample, clamped to the last entry.
    let p99 = sorted[(sorted.len().saturating_sub(1)).min((sorted.len() * 99) / 100)];
    let p50 = sorted[sorted.len() / 2];
    println!(
        "M10 A3 load: n={} p50={p50:.3?} p99={p99:.3?}",
        sorted.len()
    );
    if p99 >= Duration::from_millis(10) && host_load_is_high() {
        eprintln!("skipping sync_tabs p99 timing assertion: host load > 8 (was {p99:.3?})");
        return Ok(());
    }
    assert!(
        p99 < Duration::from_millis(10),
        "p99 sync_tabs ack must stay under 10 ms, was {p99:.3?}"
    );
    Ok(())
}

/// One load client: opens a session, then sends `rate` requests per second
/// (either `tab.sync` acks — timed — or `dashboard.get` reads).
async fn load_loop(
    mut reader: BufReader<UnixStream>,
    seconds: u64,
    per_second: u32,
    sync: bool,
) -> anyhow::Result<Vec<Duration>> {
    send(
        &mut reader,
        "h0",
        "session.open",
        serde_json::json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    let caps = read_json(&mut reader).await?;
    assert_eq!(caps["kind"], "response", "load client handshake");

    let mut latencies = Vec::new();
    let tick = Duration::from_millis(1000 / u64::from(per_second.max(1)));
    let tab = TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: i64::from(per_second),
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: "load".into(),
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
    for i in 0..(seconds * u64::from(per_second)) {
        let started = Instant::now();
        if sync {
            let mut batch = tab.clone();
            batch.tab_id = i64::try_from(i % 512)?;
            send(
                &mut reader,
                &format!("s{i}"),
                "tab.sync",
                serde_json::json!({"browser": "brave", "tabs": [batch]}),
            )
            .await?;
        } else {
            send(
                &mut reader,
                &format!("d{i}"),
                "dashboard.get",
                serde_json::json!({}),
            )
            .await?;
        }
        // Session heartbeats interleave with replies; skip events until the
        // correlated response arrives.
        let mut reply = read_json(&mut reader).await?;
        while reply["kind"] != "response" {
            reply = read_json(&mut reader).await?;
        }
        if sync {
            latencies.push(started.elapsed());
        }
        tokio::time::sleep(tick.saturating_sub(started.elapsed())).await;
    }
    Ok(latencies)
}

/// CREW rule: wall-clock timing gates skip when the shared host is loaded
/// (1-minute load average above 8) — the ratio-free absolute samples are
/// only meaningful on an idle machine.
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}
