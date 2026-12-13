//! M61 (`docs/milestones/M61.md`) — reliable browser focus: the activation
//! the daemon performs is verified against the frontmost app and failures
//! are reported, never silent. Acceptance criteria pinned here, quoted for
//! plan-fidelity:
//!
//! - **M61 A2** — "Failed focus produces a visible, actionable message,
//!   never a silent no-op." A focus that times out with another app
//!   frontmost pushes a coded `focus_report` (`E5002`) before the tab
//!   command; a focus the probe could not observe pushes no failure claim
//!   (INV-15: unknown is not failure).
//! - **M61 T3** — the tab command rides only after the bounded activation
//!   settle (the verification runs to completion first).

use braid_daemon::{Daemon, RegistryHandle};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m61-focus-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The daemon keeps the fake platform handle so tests script the frontmost
/// answer the verification engine observes.
async fn daemon_with() -> anyhow::Result<(Daemon, FakePlatform)> {
    let platform = FakePlatform::new();
    let (push_tx, _rx) = tokio::sync::broadcast::channel::<String>(16);
    let daemon = Daemon::start(BraidConfig::default(), push_tx, platform.handles()).await?;
    Ok((daemon, platform))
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

async fn subscribe(
    sock: &Path,
    tag: &str,
    browser: &str,
    profile_id: &str,
) -> anyhow::Result<BufReader<UnixStream>> {
    let mut reader = connect(sock).await?;
    let sub =
        serde_json::json!({"type": "subscribe_host", "browser": browser, "profile_id": profile_id});
    send_line(&mut reader, &sub.to_string()).await?;
    let cfg = read_line(&mut reader).await?;
    assert!(
        cfg.contains("sync_config"),
        "{tag}: config broadcast must come first, got: {cfg}"
    );
    Ok(reader)
}

fn tab_payload(browser: &str) -> TabContextPayload {
    TabContextPayload {
        browser: browser.to_string(),
        window_id: 3,
        tab_id: 9,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".to_string(),
        title: "t".to_string(),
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
    }
}

/// M61 T2 verified path: the scripted frontmost matches the target, so the
/// focus lands and only the routed command is pushed — no failure claim.
#[tokio::test]
async fn verified_focus_pushes_only_the_tab_command() -> anyhow::Result<()> {
    let (daemon, platform) = daemon_with().await?;
    let sock = spawn_server("verified", daemon.registry.clone())?;
    let mut host = subscribe(&sock, "brave", "brave", "work").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    platform.windows.set_frontmost("Brave Browser", "chat");
    daemon
        .registry
        .focus_tab(tab_payload("brave"), "work".to_string())
        .await;

    let hit = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut host))
        .await
        .map_err(|e| anyhow::anyhow!("command must arrive after verified focus: {e}"))??;
    assert!(hit.contains("browser_command"), "got: {hit}");
    // No failure claim may follow a verified focus: the next push (if any)
    // within the settle window must not be a focus_report.
    let extra = tokio::time::timeout(Duration::from_millis(400), read_line(&mut host)).await;
    if let Ok(Ok(line)) = extra {
        assert!(
            !line.contains("focus_report"),
            "verified focus must not push a failure report: {line}"
        );
    }
    Ok(())
}

/// M61 A2: the focus times out with Finder frontmost — the daemon pushes
/// the coded, actionable `focus_report` (E5002, honest frontmost) BEFORE
/// the tab command, and still routes the command (M61 T3 ordering).
#[tokio::test]
async fn failed_focus_pushes_coded_report_before_command() -> anyhow::Result<()> {
    let (daemon, platform) = daemon_with().await?;
    let sock = spawn_server("failed", daemon.registry.clone())?;
    let mut host = subscribe(&sock, "brave", "brave", "work").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    platform.windows.set_frontmost("Finder", "Downloads");
    daemon
        .registry
        .focus_tab(tab_payload("brave"), "work".to_string())
        .await;

    let report = tokio::time::timeout(Duration::from_millis(2_500), read_line(&mut host))
        .await
        .map_err(|e| anyhow::anyhow!("M61 A2: failed focus must push a visible report: {e}"))??;
    assert!(report.contains("focus_report"), "got: {report}");
    assert!(report.contains(r#""code":"E5002""#), "coded: {report}");
    assert!(report.contains(r#""verified":false"#), "honest: {report}");
    assert!(report.contains("timed_out"), "note: {report}");
    assert!(
        report.contains(r#""frontmost":"finder""#),
        "actionable observation: {report}"
    );

    let cmd = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut host))
        .await
        .map_err(|e| anyhow::anyhow!("tab command still routed after report: {e}"))??;
    assert!(cmd.contains("browser_command"), "got: {cmd}");
    Ok(())
}

/// INV-15 in the wire surface: the frontmost probe answering empty is
/// "cannot observe" — the daemon pushes no failure report (unknown is not
/// failure) and keeps routing the command.
#[tokio::test]
async fn unobservable_probe_claims_no_failure() -> anyhow::Result<()> {
    let (daemon, platform) = daemon_with().await?;
    let sock = spawn_server("unobservable", daemon.registry.clone())?;
    let mut host = subscribe(&sock, "brave", "brave", "work").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // The fake default: no frontmost answer at all.
    platform.windows.set_frontmost("", "");
    daemon
        .registry
        .focus_tab(tab_payload("brave"), "work".to_string())
        .await;

    let hit = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut host))
        .await
        .map_err(|e| anyhow::anyhow!("command must still arrive: {e}"))??;
    assert!(hit.contains("browser_command"), "got: {hit}");
    let extra = tokio::time::timeout(Duration::from_millis(400), read_line(&mut host)).await;
    if let Ok(Ok(line)) = extra {
        assert!(
            !line.contains("focus_report"),
            "unobservable probe must not claim failure: {line}"
        );
    }
    Ok(())
}
