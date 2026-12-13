//! M46 demo (`docs/milestones/M46.md`): host identity and profile-aware
//! command routing over a live in-process daemon — the runnable form of the
//! A1 criterion ("a command for browser A/profile 1 never reaches browser B
//! or profile 2").
//!
//! Run: `cargo run -p braid-daemon --example host_routing_demo`

use braid_daemon::Daemon;
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// Boots the daemon + socket server, subscribes two fake hosts with
/// different profiles of the same browser plus one other-browser host, then
/// fires one focus command per profile and prints the delivery matrix.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let (push_tx, rx) = tokio::sync::broadcast::channel::<String>(16);
    std::mem::drop(rx);
    let daemon = Daemon::start(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
    )
    .await?;

    let root = std::env::temp_dir().join(format!("braid-m46-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let sock = root.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });

    let connect_subscribe =
        |sock: std::path::PathBuf, browser: &'static str, profile: &'static str| {
            Box::pin(async move {
                let stream = UnixStream::connect(&sock).await?;
                let mut reader = BufReader::new(stream);
                let sub = serde_json::json!({
                    "type": "subscribe_host",
                    "browser": browser,
                    "profile_id": profile,
                });
                reader
                    .get_mut()
                    .write_all(sub.to_string().as_bytes())
                    .await?;
                reader.get_mut().write_all(b"\n").await?;
                reader.get_mut().flush().await?;
                let mut cfg = String::new();
                reader.read_line(&mut cfg).await?;
                anyhow::ensure!(cfg.contains("sync_config"), "config broadcast first: {cfg}");
                Ok::<_, anyhow::Error>(reader)
            })
        };

    let mut arc_work = connect_subscribe(sock.clone(), "arc", "work").await?;
    let mut arc_personal = connect_subscribe(sock.clone(), "arc", "personal").await?;
    let mut firefox_work = connect_subscribe(sock.clone(), "firefox", "work").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let payload = |title: &str| TabContextPayload {
        browser: "arc".to_string(),
        window_id: 3,
        tab_id: 9,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".to_string(),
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

    for profile in ["work", "personal"] {
        daemon
            .registry
            .focus_tab(payload(&format!("tab for {profile}")), profile.to_string())
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        let work_line = nonblocking_line(&mut arc_work).await?;
        let personal_line = nonblocking_line(&mut arc_personal).await?;
        let firefox_line = nonblocking_line(&mut firefox_work).await?;
        println!("focus command for arc/{profile}:");
        println!("  arc/work       -> {}", describe(&work_line));
        println!("  arc/personal   -> {}", describe(&personal_line));
        println!("  firefox/work   -> {}", describe(&firefox_line));
    }

    let _ = daemon.shutdown().await;
    std::fs::remove_dir_all(&root).ok();
    Ok(())
}

/// Reads whatever is buffered (short wait), empty-handed when nothing was
/// routed to this host — the "must NOT receive" half of A1.
async fn nonblocking_line(reader: &mut BufReader<UnixStream>) -> anyhow::Result<String> {
    let mut line = String::new();
    match tokio::time::timeout(Duration::from_millis(300), reader.read_line(&mut line)).await {
        Ok(Ok(n)) if n > 0 => Ok(line.trim().to_string()),
        _ => Ok(String::new()),
    }
}

fn describe(line: &str) -> String {
    if line.is_empty() {
        "no command (correctly scoped out)".to_string()
    } else if line.contains("browser_command") {
        format!("received {line}")
    } else {
        format!("unexpected payload: {line}")
    }
}
