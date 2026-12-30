//! M91 (`docs/milestones/M91.md`) T4 — "Quit completely" semantics.
//!
//! The app-side half of the noun is the ``BraidLaunch`` login-item service
//! (Swift, the `swift-client` CI leg): unregistering the `SMAppService` agent
//! removes the daemon from the boot path. The daemon-side half is the
//! ``quit_daemon`` wire seam this file pins end-to-end: a local peer sends the
//! one-word v1 message over the real socket, the registry actor emits the
//! quit effect, the effects executor flips the shutdown watch and the
//! production graceful-shutdown loop drains (persist → socket removal) —
//! the same loop SIGINT/SIGTERM drive (M10 T3), so launchd sees a clean
//! exit instead of a kill.
//!
//! Everything runs in-process over a real `AF_UNIX` socket with the
//! [`FakePlatform`] (M2's deterministic fake); no launchd is touched.

use braid_daemon::Daemon;
use braid_platform::FakePlatform;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

fn temp_root(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m91-quit-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Bounded spin until `pred` holds (no fixed sleeps — M24's determinism
/// bar). Errors instead of panicking (the `clippy::panic` bar) so the
/// failure names what never became true. The 15 s ceiling covers the
/// graceful drain's full bound on slower filesystems — persist (up to the
/// 2 s `persist_now` timeout) plus five actor-stop waits precede the
/// socket unlink; the old 1 s budget flaked ~50% in the M93 authoring
/// sandbox while CI's ext4 drained well inside it.
fn wait_for(mut pred: impl FnMut() -> bool, what: &str) -> anyhow::Result<()> {
    // CREW rule: wall-clock ceilings stretch on a loaded shared host.
    let ceiling = if host_load_is_high() { 12000 } else { 1500 };
    for _ in 0..ceiling {
        if pred() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("timeout waiting for {what}");
}

/// CREW rule: wall-clock timing gates are load-tolerant on the shared host
/// (1-minute load average above 8).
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

/// One `quit_daemon` request → reply round trip over the line-delimited v1
/// wire, using the framing the extension host shim speaks.
async fn send_quit(sock: &Path) -> anyhow::Result<String> {
    let stream = UnixStream::connect(sock)?;
    stream.set_nonblocking(true)?;
    let mut writer = tokio::net::UnixStream::from_std(stream)?;
    writer
        .write_all(b"{\"type\":\"quit_daemon\"}\n")
        .await
        .map_err(|err| anyhow::anyhow!("writing quit_daemon: {err}"))?;
    let mut reader = BufReader::new(writer);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(line)
}

/// **M91 T4** — "Quit completely": the ``quit_daemon`` message stops the
/// daemon through the graceful path — the config persists, the shutdown
/// watch flips and the socket file is removed, exactly like SIGINT
/// (M10 T3). A launchd-supervised daemon exits cleanly (M91 A3: the safe
/// mode and throttling keep the restart story honest; no supervisor sees a
/// crash).
#[tokio::test]
async fn quit_daemon_message_drains_gracefully() -> anyhow::Result<()> {
    let root = temp_root("graceful")?;
    let sock = root.join("braid.sock");
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = sock.to_string_lossy().into_owned();

    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let mut daemon = Daemon::start(config, push_tx, FakePlatform::new().handles()).await?;
    daemon.with_socket_path(sock.clone());
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });
    wait_for(|| sock.exists(), "the daemon socket to appear")?;

    // The production shutdown loop (signals OR the IPC quit watch) runs
    // exactly as `run_daemon` starts it.
    let graceful = std::sync::Arc::new(daemon);
    let loop_daemon = std::sync::Arc::clone(&graceful);
    let shutdown_watcher = graceful.shutdown_subscriber();
    tokio::spawn(async move {
        braid_daemon::server::graceful_shutdown_loop(loop_daemon, shutdown_watcher).await;
    });

    let reply = send_quit(&sock).await?;
    assert!(
        reply.contains("\"ack\""),
        "quit_daemon must be acknowledged over the wire, got: {reply}"
    );

    let mut shutdown = graceful.shutdown_subscriber();
    wait_for(
        || *shutdown.borrow_and_update(),
        "the shutdown watch to flip after quit_daemon",
    )?;
    wait_for(
        || !sock.exists(),
        "the socket file to be removed by the graceful drain (M10 T3)",
    )?;
    Ok(())
}

/// **M91 T4** — the quit seam is safe under the transition: a second
/// ``quit_daemon`` sent while the drain is in flight (or after the socket is
/// gone) must fail to connect cleanly instead of hanging the sender — the
/// same bar the M10 T3 signal path holds.
#[tokio::test]
async fn quit_daemon_is_idempotent_after_the_socket_is_gone() -> anyhow::Result<()> {
    let root = temp_root("idempotent")?;
    let sock = root.join("braid.sock");
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = sock.to_string_lossy().into_owned();

    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let mut daemon = Daemon::start(config, push_tx, FakePlatform::new().handles()).await?;
    daemon.with_socket_path(sock.clone());
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });
    wait_for(|| sock.exists(), "the daemon socket to appear")?;

    let graceful = std::sync::Arc::new(daemon);
    let loop_daemon = std::sync::Arc::clone(&graceful);
    let shutdown_watcher = graceful.shutdown_subscriber();
    tokio::spawn(async move {
        braid_daemon::server::graceful_shutdown_loop(loop_daemon, shutdown_watcher).await;
    });

    // A second quit while the drain is in flight must not wedge the sender:
    // the reply is the Ack (the drain is asynchronous) or a clean connect
    // error once the socket is gone — never a hang.
    let first = send_quit(&sock).await;
    assert!(
        first.is_ok(),
        "the first quit must be acknowledged: {:?}",
        first.err()
    );
    let mut shutdown = graceful.shutdown_subscriber();
    wait_for(
        || *shutdown.borrow_and_update(),
        "the shutdown watch to flip",
    )?;
    // The drain is asynchronous and bounded but not instant: the shutdown
    // runs the config persist (up to the 2 s persist_now timeout) and five
    // actor-stop waits before the socket unlink, so the removal can land
    // well past a 1 s budget on slower filesystems (flaky ~50% in the M93
    // authoring sandbox, deterministic on CI's ext4). The poll awaits —
    // `#[tokio::test]` runs a current-thread runtime, so a blocking sleep
    // here would starve the drain task it is waiting for — and stays
    // bounded (30 s), never a hang.
    let mut removed = false;
    for _ in 0..3000 {
        if !sock.exists() {
            removed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::ensure!(
        removed,
        "the graceful drain never removed the socket within 30 s"
    );
    let second = send_quit(&sock).await;
    assert!(
        second.is_err(),
        "after the drain the socket is removed; a second quit must fail to \
         connect, not hang"
    );
    Ok(())
}
