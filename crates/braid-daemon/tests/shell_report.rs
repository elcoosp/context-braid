//! M184 (`docs/milestones/M184.md`) — the shell-integration wire-up on
//! the protocol v2 router: the prompt hooks' `shell.report` method folds
//! through the daemon-side command tracker and raises the A2
//! notification on the platform notifier seam.
//!
//! The plan-pinning acceptance criterion (quoted where the test pins it):
//!
//! > **A2.** A 30 s command in an unfocused terminal produces one
//! > notification with exit status.
//!
//! The INV-10 field budgets and the honest ack (`notified`) ride the same
//! round trip. The harness mirrors `repo_catalogue_v2.rs`.

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::v2::ShellReportParams;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tokio::time::Duration;

const THIRTY_S: u64 = 30_000;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m184-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn preexec(focused: bool) -> ShellReportParams {
    ShellReportParams {
        phase: "preexec".to_string(),
        cwd: "/repo".to_string(),
        branch: "feat/x".to_string(),
        duration_ms: 0,
        exit_status: 0,
        terminal_focused: focused,
    }
}

fn precmd(duration_ms: u64, exit: i32, focused: bool) -> ShellReportParams {
    ShellReportParams {
        phase: "precmd".to_string(),
        cwd: "/repo".to_string(),
        branch: "feat/x".to_string(),
        duration_ms,
        exit_status: exit,
        terminal_focused: focused,
    }
}

async fn registry() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

async fn spawn_server(tag: &str, reg: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, reg, SessionConfig::default()).await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn open_session(reader: &mut BufReader<UnixStream>) -> anyhow::Result<()> {
    let open = json!({"v": 2, "id": "o", "kind": "request", "method": "session.open",
        "params": {"role": "cli", "client_version": "0.2.0"}});
    let stream = reader.get_mut();
    stream.write_all(open.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(())
}

async fn rpc(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let envelope = json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params});
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// **A2** (the plan-pinning test): "A 30 s command in an unfocused
/// terminal produces one notification with exit status." Over the wire:
/// preexec → precmd(30 s, exit 1, unfocused) answers `notified = true`;
/// the duplicate precmd answers `notified = false` (exactly-once).
#[tokio::test]
async fn a2_long_command_in_an_unfocused_terminal_notifies_once() -> anyhow::Result<()> {
    let sock = spawn_server("a2", registry().await?).await?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader).await?;

    let reply = rpc(
        &mut reader,
        "r1",
        "shell.report",
        serde_json::to_value(preexec(false))?,
    )
    .await?;
    assert_eq!(reply["kind"], "response");
    assert_eq!(
        reply["result"]["notified"], false,
        "a preexec never notifies"
    );

    let reply = rpc(
        &mut reader,
        "r2",
        "shell.report",
        serde_json::to_value(precmd(THIRTY_S, 1, false))?,
    )
    .await?;
    assert_eq!(
        reply["result"]["notified"], true,
        "A2: the 30 s unfocused command notifies"
    );

    // A2: "one notification" — a duplicate precmd for the same command is
    // answered honestly without a second notification.
    let reply = rpc(
        &mut reader,
        "r3",
        "shell.report",
        serde_json::to_value(precmd(THIRTY_S, 1, false))?,
    )
    .await?;
    assert_eq!(
        reply["result"]["notified"], false,
        "A2: the duplicate precmd never re-notifies"
    );

    Ok(())
}

/// T2: "suppressed when the terminal is focused" — the focused precmd is
/// answered with `notified = false`.
#[tokio::test]
async fn t2_focused_terminal_suppresses_the_notification() -> anyhow::Result<()> {
    let sock = spawn_server("focused", registry().await?).await?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader).await?;

    let _ = rpc(
        &mut reader,
        "f1",
        "shell.report",
        serde_json::to_value(preexec(true))?,
    )
    .await?;
    let reply = rpc(
        &mut reader,
        "f2",
        "shell.report",
        serde_json::to_value(precmd(THIRTY_S, 0, true))?,
    )
    .await?;
    assert_eq!(
        reply["result"]["notified"], false,
        "T2: the focused terminal suppresses the notification"
    );
    Ok(())
}

/// T2: "above a configurable threshold" — a 5 s command is below the
/// default 30 s threshold and notifies nothing.
#[tokio::test]
async fn t2_short_command_notifies_nothing() -> anyhow::Result<()> {
    let sock = spawn_server("short", registry().await?).await?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader).await?;

    let _ = rpc(
        &mut reader,
        "s1",
        "shell.report",
        serde_json::to_value(preexec(false))?,
    )
    .await?;
    let reply = rpc(
        &mut reader,
        "s2",
        "shell.report",
        serde_json::to_value(precmd(5_000, 0, false))?,
    )
    .await?;
    assert_eq!(
        reply["result"]["notified"], false,
        "T2: below the threshold"
    );
    Ok(())
}

/// T3: "robust when the daemon is down" shape on the wire — a spurious
/// precmd without a matching preexec notifies nothing (no fabricated
/// notification).
#[tokio::test]
async fn t3_spurious_precmd_notifies_nothing() -> anyhow::Result<()> {
    let sock = spawn_server("spurious", registry().await?).await?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader).await?;

    let reply = rpc(
        &mut reader,
        "p1",
        "shell.report",
        serde_json::to_value(precmd(THIRTY_S, 0, false))?,
    )
    .await?;
    assert_eq!(
        reply["result"]["notified"], false,
        "T3: no preexec, no notification"
    );
    Ok(())
}

/// INV-10: the untrusted peer fields are size-bounded and rejected
/// wholesale with the coded validation error.
#[tokio::test]
async fn shell_report_params_are_size_bounded() -> anyhow::Result<()> {
    let sock = spawn_server("bounds", registry().await?).await?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader).await?;

    let mut params = preexec(false);
    params.cwd = "x".repeat(4096);
    let reply = rpc(
        &mut reader,
        "b1",
        "shell.report",
        serde_json::to_value(params)?,
    )
    .await?;
    assert_eq!(reply["kind"], "error", "oversized cwd is rejected");
    Ok(())
}

/// A2 (the notifier seam, unit level): the notification the fold raises
/// carries the exit status and the duration in the copy — asserted on the
/// `FakePlatform`'s recorded notifications.
#[test]
fn a2_notification_copy_carries_exit_status_and_duration() {
    use braid_daemon::actors::registry::RegistryMsg;
    use braid_platform::AlertKind;
    use tokio::sync::{mpsc, oneshot};

    let (tx, _rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let notifier = Arc::clone(&fake.notifier);
    let mut st = braid_daemon::state::DaemonState::new(BraidConfig::default(), tx, fake.handles());

    let (effects_tx, _effects_rx) = mpsc::channel(8);
    let (reply_tx, mut reply_rx) = oneshot::channel();
    st.shell_tracker
        .on_preexec(&braid_model::shell::PromptReport::preexec(
            "/repo", "feat/x", false,
        ));
    let msg = RegistryMsg::ShellReport {
        params: precmd(THIRTY_S, 1, false),
        reply: reply_tx,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    // The sync arm answers the caller synchronously and records the banner
    // on the platform notifier; it emits no effect on this path, so there is
    // nothing to await here — the pre-c01e77e7-follow-up
    // `effects_rx.recv().await` deadlocked the test (nothing ever sends).
    rt.block_on(async move {
        braid_daemon::actors::registry_shell::process_shell_msg(&mut st, msg, &effects_tx);
    });
    let result = reply_rx
        .try_recv()
        .expect("the arm answered the caller")
        .expect("the fold succeeded");
    assert!(result.notified, "A2: the fold raised the notification");
    let recorded = notifier.recorded();
    assert_eq!(recorded.len(), 1, "A2: exactly one notification");
    assert_eq!(recorded[0].kind, AlertKind::NeedsAttention);
    assert!(
        recorded[0].raw_title.contains("30") && recorded[0].raw_title.contains("exit 1"),
        "A2: with exit status + duration, got: {}",
        recorded[0].raw_title
    );
}

use std::sync::Arc;
