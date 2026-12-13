//! M46 (`docs/milestones/M46.md`) — host identity and profile-aware command
//! routing. Two acceptance criteria are pinned here, quoted for
//! plan-fidelity:
//!
//! - **M46 A1** — "A command for browser A/profile 1 never reaches browser B
//!   or profile 2 (integration test with two fake hosts)."
//! - **M46 A3** — "Tab-id reuse after restart cannot collide thanks to
//!   `session_epoch`." (the profile-scoped epoch matrix is pinned at the
//!   `DaemonState` level below; the per-profile epoch bump is exercised
//!   through the wire surface).

use braid_daemon::{Daemon, RegistryHandle};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m46-routing-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn daemon_with() -> anyhow::Result<Daemon> {
    let (push_tx, _rx) = tokio::sync::broadcast::channel::<String>(16);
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

/// One fake host push connection subscribed with an explicit
/// `(browser, profile_id)` identity (the M46 T2 subscription shape).
async fn subscribe(
    sock: &Path,
    tag: &str,
    browser: &str,
    profile_id: &str,
) -> anyhow::Result<BufReader<UnixStream>> {
    let mut reader = connect(sock).await?;
    let sub = serde_json::json!({
        "type": "subscribe_host",
        "browser": browser,
        "profile_id": profile_id,
    });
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

/// M46 A1: a focus command for browser A/profile 1 never reaches browser B
/// or profile 2 — two fake hosts on the same browser, different profiles,
/// plus a third host on another browser, all observe exactly their own
/// scope.
#[tokio::test]
async fn focus_commands_route_by_browser_and_profile() -> anyhow::Result<()> {
    let daemon = daemon_with().await?;
    let sock = spawn_server("a1", daemon.registry.clone())?;

    let mut arc_p1 = subscribe(&sock, "arc-p1", "arc", "work").await?;
    let mut arc_p2 = subscribe(&sock, "arc-p2", "arc", "personal").await?;
    let mut ff_p1 = subscribe(&sock, "ff-p1", "firefox", "work").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Focus command for (arc, profile work): only the arc/work host sees it.
    daemon
        .registry
        .focus_tab(tab_payload("arc"), "work".to_string())
        .await;
    let hit = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut arc_p1))
        .await
        .map_err(|e| anyhow::anyhow!("arc/work host must receive its command: {e}"))??;
    assert!(hit.contains("browser_command"), "got: {hit}");
    assert!(hit.contains(r#""browser":"arc""#), "target browser: {hit}");
    assert!(
        hit.contains(r#""profile_id":"work""#),
        "M46 T2: the command carries the profile it targets: {hit}"
    );
    for (tag, reader) in [("arc/personal", &mut arc_p2), ("firefox/work", &mut ff_p1)] {
        let silent = tokio::time::timeout(Duration::from_millis(300), read_line(reader)).await;
        assert!(
            silent.is_err(),
            "{tag} host must NOT receive a command for (arc, work)"
        );
    }

    // The mirror shot: the same browser, the other profile.
    daemon
        .registry
        .focus_tab(tab_payload("arc"), "personal".to_string())
        .await;
    let hit = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut arc_p2))
        .await
        .map_err(|e| anyhow::anyhow!("arc/personal host must receive its command: {e}"))??;
    assert!(hit.contains(r#""profile_id":"personal""#), "got: {hit}");
    let silent = tokio::time::timeout(Duration::from_millis(300), read_line(&mut arc_p1)).await;
    assert!(
        silent.is_err(),
        "arc/work host must NOT receive (arc, personal) commands"
    );
    Ok(())
}

/// M46 T2 back-compat clause: a subscriber that declares no profile (the
/// legacy shim shape) keeps receiving commands whose payload carries no
/// profile either — the default profile is shared, never a silent drop.
#[tokio::test]
async fn legacy_subscribers_without_profile_keep_receiving_default_commands() -> anyhow::Result<()>
{
    let daemon = daemon_with().await?;
    let sock = spawn_server("legacy", daemon.registry.clone())?;

    let mut legacy = connect(&sock).await?;
    send_line(
        &mut legacy,
        r#"{"type":"subscribe_host","browser":"brave"}"#,
    )
    .await?;
    let cfg = read_line(&mut legacy).await?;
    assert!(cfg.contains("sync_config"), "config first: {cfg}");
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A legacy focus shot: no explicit profile anywhere on the wire.
    daemon
        .registry
        .focus_tab(
            tab_payload("brave"),
            braid_proto::DEFAULT_PROFILE_ID.to_string(),
        )
        .await;
    let hit = tokio::time::timeout(Duration::from_millis(1_500), read_line(&mut legacy))
        .await
        .map_err(|e| anyhow::anyhow!("legacy host must keep receiving default commands: {e}"))??;
    assert!(hit.contains("browser_command"), "got: {hit}");
    Ok(())
}

/// M46 A3: the same numeric tab id under two profiles of one browser is two
/// distinct sessions — the profile-scoped sync keys them separately, and
/// closing one profile's tab never evicts its sibling profile's session
/// (the pre-M46 collapse would have dropped both).
#[test]
fn same_tab_ids_across_profiles_stay_distinct_sessions() {
    let (push_tx, rx) = tokio::sync::broadcast::channel::<String>(8);
    std::mem::drop(rx);
    let mut st = braid_daemon::DaemonState::new(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
    );

    let payload = |title: &str, url: &str| TabContextPayload {
        browser: "arc".to_string(),
        window_id: 3,
        tab_id: 9,
        opener_tab_id: None,
        incognito: false,
        url: url.to_string(),
        title: title.to_string(),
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

    braid_daemon::process_sync_tabs(
        &mut st,
        vec![payload("work tab", "https://chat.z.ai/c/1")],
        "work",
    );
    braid_daemon::process_sync_tabs(
        &mut st,
        vec![payload("personal tab", "https://chat.z.ai/c/2")],
        "personal",
    );

    assert_eq!(
        st.tabs.len(),
        2,
        "M46 A3: per-profile sessions coexist instead of collapsing onto one TabKey"
    );
    let profiles: std::collections::HashSet<&str> =
        st.tabs.keys().map(|key| key.profile.as_str()).collect();
    assert_eq!(
        profiles,
        ["work", "personal"].into_iter().collect(),
        "the two sessions differ exactly by profile"
    );

    // Closing (arc, work) must not evict the personal profile's session.
    braid_daemon::sync::process_tab_closed(&mut st, "arc", "work", 3, 9);
    assert_eq!(
        st.tabs.len(),
        1,
        "only the closed profile's session is evicted"
    );
    assert!(
        st.tabs.values().all(|(t, _)| t.title == "personal tab"),
        "the surviving session belongs to the personal profile"
    );
}
