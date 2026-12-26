//! M54 example (`docs/milestones/M54.md`, `docs/asp.md`): a self-contained
//! Agent Status Protocol demo. It starts an in-process daemon on the
//! deterministic [`FakePlatform`], then reports one agent session through
//! the machine-compatible state sequence (working → idle → working →
//! `needs_attention` → working → completed, `docs/asp.md` §4) — one report
//! per state, the exact shape the shell helpers emit — and prints the
//! cockpit snapshot after each report.
//!
//! Run with `cargo run -p braid-cli --example asp_report_demo` — no daemon
//! installation, no browser, no macOS required.

use braid_cli::query::DaemonClient;
use braid_platform::FakePlatform;
use braid_proto::v2::{AspReportParams, AspReportResult, AspState};

fn main() -> anyhow::Result<()> {
    // A scratch root keeps the demo hermetic: its own socket, its own
    // repositories directory.
    let root = std::env::temp_dir().join(format!(
        "braid-asp-demo-{}",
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
    config.notifications.min_working_ms = 0;

    // The demo owns the platform so it can advance the daemon's fake clock
    // one dwell window per state (the M38 machine's hold window, §4).
    let platform = FakePlatform::new();
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon = braid_daemon::Daemon::start(config, push_tx, platform.handles()).await?;
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;

    // Wait for the socket, then drive the session the way the published
    // reference helpers (`examples/asp/asp-report.sh`) do — one
    // `braid agent report` per state.
    let mut deadline = 100;
    while !socket.exists() && deadline > 0 {
        deadline -= 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let steps: [(&str, AspState, Option<&str>); 6] = [
        (
            "working",
            AspState::Working,
            Some("refactoring the auth module"),
        ),
        ("idle", AspState::Idle, None),
        ("working", AspState::Working, None),
        (
            "needs_attention",
            AspState::NeedsAttention,
            Some("needs permission to run the test suite"),
        ),
        ("working", AspState::Working, None),
        ("completed", AspState::Completed, None),
    ];
    for (index, (label, state, title)) in steps.iter().enumerate() {
        // One dwell window per state (the M38 machine's hold window, §4) on
        // the daemon's fake clock, standing in for real-world dwell time.
        platform.clock.advance(2_000);
        let params = AspReportParams {
            state: *state,
            agent: "claude-code".to_string(),
            session_id: "demo-1".to_string(),
            // The location hint is sticky per session; the first report
            // carries it and the rest omit it (docs/asp.md §4).
            repo: Some(repo_dir.to_string_lossy().into_owned()),
            cwd: None,
            title: title.map(str::to_string),
            progress: None,
            url: None,
            branch: None,
            focused: None,
        };
        let mut client = DaemonClient::connect(&socket)?;
        let result: AspReportResult = client.request("asp.report", &params)?;
        // The read-your-writes wait bounds the snapshot catch-up; a short
        // sleep lets the refresh pipeline publish before we look.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let mut client = DaemonClient::connect(&socket)?;
        let payload = client.dashboard()?;
        let session = payload
            .projects
            .iter()
            .flat_map(|project| project.tabs.iter())
            .find(|tab| tab.browser == "claude-code");
        let seen = session.map_or_else(
            || "gone".to_string(),
            |tab| {
                let status = match tab.status {
                    braid_model::domain::AgentStatus::Working => "working",
                    braid_model::domain::AgentStatus::NeedsAttention => "needs_attention",
                    braid_model::domain::AgentStatus::Completed => "completed",
                    braid_model::domain::AgentStatus::Idle => "idle",
                };
                format!("{} [{status}]", tab.title)
            },
        );
        println!(
            "{:>2}. {label:>15}  →  cockpit: {seen}  (session expires in {} s)",
            index + 1,
            result.expires_in_ms / 1_000
        );
    }
    println!();
    println!("equivalent shell helper (no-op when the daemon is absent):");
    println!("  braid agent report --state working --agent claude-code \\");
    println!("      --session demo-1 --repo \"$PWD\" >/dev/null 2>&1 || true");
    Ok(())
}
