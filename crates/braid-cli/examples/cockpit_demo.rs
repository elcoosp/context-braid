//! M19 example (`docs/milestones/M19.md`): a self-contained cockpit demo
//! that starts an in-process daemon on the deterministic [`FakePlatform`],
//! seeds one tracked agent session through the daemon's own `tab.sync`
//! path, and drives the new CLI query commands end-to-end against it.
//!
//! Run with `cargo run -p braid-cli --example cockpit_demo` — no daemon
//! installation, no browser, no macOS required.

use braid_cli::query::{DaemonClient, Output};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_platform::FakePlatform;
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    // A scratch root keeps the demo hermetic: its own socket, its own
    // repositories directory.
    let root = std::env::temp_dir().join(format!(
        "braid-cockpit-demo-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&root)?;
    let repos_root = root.join("Repos");
    let repo_dir = repos_root.join("context-braid");
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;

    let mut config = braid_model::BraidConfig::default();
    let socket = root.join("braid.sock");
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon =
            braid_daemon::Daemon::start(config, push_tx, FakePlatform::new().handles()).await?;
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;

    // Wait for the socket, then seed one agent session the way the browser
    // extension does (idempotent tab.sync over protocol v2).
    let mut deadline = 100;
    while !socket.exists() && deadline > 0 {
        deadline -= 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut client = DaemonClient::connect(&socket)?;
    client.tab_sync(
        "chromium",
        vec![TabContextPayload {
            browser: "chromium".to_string(),
            window_id: 1,
            tab_id: 7,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.example.com/c/context-braid".to_string(),
            title: "context-braid — fix the CLI roster".to_string(),
            context_snippet: String::new(),
            status: AgentStatus::Working,
            is_focused: true,
            window_bounds: None,
            updated_at_ms: 1_700_000_000_000,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        }],
    )?;

    // The demo repo appears once the refresh pipeline publishes it.
    let payload = loop {
        let mut client = DaemonClient::connect(&socket)?;
        let payload = client.dashboard()?;
        if payload
            .projects
            .iter()
            .any(|project| project.repo_name == "context-braid")
        {
            break payload;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };

    println!("== braid cockpit demo (M19) ==");
    print!("{}", braid_cli::query::render_status(&payload));
    print!("{}", braid_cli::query::render_repos(&payload));

    let sessions = braid_cli::query::sessions(&socket, Output::Human)?;
    print!("{sessions}");

    // Every cockpit action has a CLI equivalent — the demo exercises the
    // safe ones (mute/unmute round-trip) and leaves the window-touching
    // ones (focus/open/jump/cycle) documented in `braid --help`.
    let until = braid_cli::query::mute(&socket, "context-braid", 60_000)?;
    println!("muted until {until} (60 s window)");
    braid_cli::query::unmute(&socket, "context-braid")?;
    println!("unmuted");

    // Best-effort scratch cleanup.
    let _: PathBuf = root;
    let _ = std::fs::remove_dir_all(&root);
    println!("demo complete");
    Ok(())
}
