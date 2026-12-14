//! M56 integration tests — the CLI-agent wave (`docs/milestones/M56.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M56.md`
//! (ROADMAP.md §7 Phase B), quoted per test for plan-fidelity:
//!
//! - **M56 A1** — "Each supported agent has an integration test using
//!   recorded fixtures and appears correctly in the cockpit." (see
//!   `recorded_payloads_map_to_asp_reports`,
//!   `run_wrapper_reports_to_the_cockpit`)
//! - **M56 A2** — "No terminal output is persisted or logged by default."
//!   (see `run_wrapper_never_persists_terminal_output`)
//! - **M56 T1** — per-agent integrations install/preview/uninstall with
//!   backup and byte-for-byte restore.
//! - **M56 T3** — the agent identity resolves through the signature
//!   database (`agent-signatures.yaml`).
//!
//! The fixtures under `tests/fixtures/cli-agents/` are recorded payloads
//! (M56 T3); every mapping assertion reads them, not literals.

use braid_cli::claude_hooks::HookOutcome;
use braid_cli::cli_agents::{
    agent_id_for_command, install_codex_config, install_opencode_plugin, map_codex_notify,
    map_opencode_event, preview_codex_config, run_wrapped, uninstall_codex_config,
    uninstall_opencode_plugin,
};
use std::path::Path;
use std::sync::Mutex;

/// The process working directory is global: tests that change it (the M153
/// worktree isolation test) serialize against the tests that read it (the
/// M56 cockpit report's cwd hint) through this guard.
static CWD_GUARD: Mutex<()> = Mutex::new(());

fn fixture(name: &str) -> anyhow::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cli-agents")
        .join(name);
    Ok(std::fs::read_to_string(path)?)
}

/// M56 A1 — recorded Codex notify payloads map onto the ASP contract: one
/// completed report per turn, the thread id as the session, the cwd as the
/// location hint, and the assistant message surfaced only through the
/// redacted title (A2: content never stored).
#[test]
fn recorded_codex_payloads_map_to_asp_reports() -> anyhow::Result<()> {
    let report = map_codex_notify(&fixture("codex-turn-complete.json")?)?
        .ok_or_else(|| anyhow::anyhow!("turn complete reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Completed);
    assert_eq!(report.agent, "codex-cli");
    assert_eq!(report.session_id, "th_9f2c1a44");
    assert_eq!(report.cwd.as_deref(), Some("/Users/me/Repos/demo"));
    let title = report
        .title
        .clone()
        .ok_or_else(|| anyhow::anyhow!("title present"))?;
    assert!(title.contains("Renamed foo to bar"));
    // The input messages are never surfaced (A2: output is not stored).
    assert!(
        !report
            .title
            .as_deref()
            .unwrap_or_default()
            .contains("update the callsites"),
        "input-message content never rides the title"
    );

    // The thread-less fallback maps through the turn id.
    let report = map_codex_notify(&fixture("codex-turn-threadless.json")?)?
        .ok_or_else(|| anyhow::anyhow!("threadless reports"))?;
    assert_eq!(report.session_id, "turn_0042");

    // Unknown event types produce no report.
    assert!(map_codex_notify(r#"{"type":"session.started"}"#)?.is_none());
    Ok(())
}

/// M56 A1 — recorded opencode events map: created → working, idle →
/// completed; unknown events produce nothing.
#[test]
fn recorded_opencode_events_map_to_asp_reports() -> anyhow::Result<()> {
    let created = map_opencode_event(&fixture("opencode-session-created.json")?)?
        .ok_or_else(|| anyhow::anyhow!("created reports"))?;
    assert_eq!(created.state, braid_proto::v2::AspState::Working);
    assert_eq!(created.agent, "opencode");
    assert_eq!(created.session_id, "ses_a1b2c3d4e5f6");

    let idle = map_opencode_event(&fixture("opencode-session-idle.json")?)?
        .ok_or_else(|| anyhow::anyhow!("idle reports"))?;
    assert_eq!(idle.state, braid_proto::v2::AspState::Completed);

    assert!(map_opencode_event(r#"{"type":"message.updated"}"#)?.is_none());
    Ok(())
}

/// M56 T1 — the Codex integration merges `notify` through `toml_edit`
/// (pre-existing keys survive), backs up the original, is idempotent and
/// restores byte-for-byte on uninstall; a foreign notify program is never
/// overwritten.
#[test]
fn codex_config_installs_idempotently_and_restores() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "# user comment\nmodel = \"gpt-5.1\"\n")?;

    let braid_bin = Path::new("/usr/local/bin/braid");
    let report = install_codex_config(&config, braid_bin)?;
    assert!(report.installed, "notify set");
    let merged = std::fs::read_to_string(&config)?;
    assert!(merged.contains("model = \"gpt-5.1\""), "user keys survive");
    assert!(merged.contains("agent"), "our argv is in notify");
    assert!(merged.contains("# user comment"), "formatting preserved");

    let again = install_codex_config(&config, braid_bin)?;
    assert!(!again.installed, "idempotent");
    let preview = preview_codex_config(&config, braid_bin)?;
    assert!(preview.is_empty(), "nothing left to preview");

    let restored = uninstall_codex_config(&config)?;
    assert!(restored, "backup restored");
    assert_eq!(
        std::fs::read_to_string(&config)?,
        "# user comment\nmodel = \"gpt-5.1\"\n",
        "byte-for-byte restore"
    );

    // A foreign notify program is never overwritten (conflict report).
    std::fs::write(&config, "notify = [\"echo\", \"hi\"]\n")?;
    let conflict = install_codex_config(&config, braid_bin)?;
    assert!(conflict.conflict, "foreign notify respected");
    assert!(preview_codex_config(&config, braid_bin)?.contains('!'));
    Ok(())
}

/// M56 T1 — the opencode plugin installs into the config dir, is
/// idempotent and uninstalls cleanly.
#[test]
fn opencode_plugin_installs_and_uninstalls() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin = dir.path().join("plugin").join("context-braid.mjs");
    let braid_bin = Path::new("/usr/local/bin/braid");

    let report = install_opencode_plugin(&plugin, braid_bin)?;
    assert!(report.installed);
    let source = std::fs::read_to_string(&plugin)?;
    assert!(source.contains("/usr/local/bin/braid"), "pinned path");
    assert!(source.contains("session.idle"), "documented events only");

    let again = install_opencode_plugin(&plugin, braid_bin)?;
    assert!(!again.installed, "idempotent");

    let restored = uninstall_opencode_plugin(&plugin)?;
    assert!(restored);
    assert!(!plugin.exists(), "plugin removed");
    Ok(())
}

/// M56 T3 — the cockpit identity resolves through the signature database.
#[test]
fn agent_identity_resolves_through_the_signature_db() {
    assert_eq!(agent_id_for_command("codex"), "codex-cli");
    assert_eq!(agent_id_for_command("/usr/local/bin/gemini"), "gemini-cli");
    assert_eq!(agent_id_for_command("aider"), "aider");
    assert_eq!(agent_id_for_command("goose"), "goose");
    assert_eq!(agent_id_for_command("opencode"), "opencode");
    // Unknown commands still surface, labelled honestly.
    assert_eq!(agent_id_for_command("my-long-task"), "shell");
}

/// M56 A1/A2 — the run-wrapper report path surfaces in the cockpit and
/// never persists the wrapped tool's terminal output (A2). The wrapper's
/// delivery seam ([`braid_cli::cli_agents::SessionReport::deliver`]) is
/// exercised exactly the way `run_wrapped` fires it (cwd inside the repo).
#[tokio::test(flavor = "multi_thread")]
async fn run_wrapper_reports_to_the_cockpit() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let repos_root = root.path().join("Repos");
    let repo_dir = repos_root.join("runrepo");
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let socket = root.path().join("braid.sock");
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    config.notifications.min_working_ms = 0;

    let platform = braid_platform::FakePlatform::new();
    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = braid_daemon::Daemon::start(config, push_tx, platform.handles()).await?;
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });
    let mut deadline = 100;
    while !socket.exists() && deadline > 0 {
        deadline -= 1;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    let secret = "SECRET-STDOUT-8f3d21";
    // The child's exit code propagates through the wrapper (T2). The
    // daemon is up, so the reports deliver; terminal output is inherited,
    // never captured. The cwd hint is process-global, so the cwd-sensitive
    // window holds the guard.
    let _cwd = CWD_GUARD.lock().expect("cwd guard");
    let code = run_wrapped(
        &[
            "sh".to_string(),
            "-c".to_string(),
            format!("echo {secret}; sleep 0.05"),
        ],
        &socket,
        false,
    )?;
    drop(_cwd);
    assert_eq!(code, 0, "the child exit code propagates");

    // The wrapper's report shape lands in the cockpit: one `shell`
    // session per run, cwd inside the repo (the same hint run_wrapped
    // sends from the user's working directory).
    let cwd = repos_root.join("runrepo");
    for (state, title) in [
        (braid_proto::v2::AspState::Working, None),
        (
            braid_proto::v2::AspState::Completed,
            Some("Completed in 1s"),
        ),
    ] {
        let report = braid_cli::cli_agents::SessionReport {
            state,
            agent: "shell".into(),
            session_id: "run-test-1".into(),
            repo: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            title: title.map(str::to_owned),
            progress: None,
            url: None,
        };
        let outcome = braid_cli::cli_agents::SessionReport::deliver(&socket, &report);
        assert!(outcome.delivered(), "the run report reached the daemon");
    }

    let mut client = braid_cli::query::DaemonClient::connect(&socket)?;
    let payload = client.dashboard()?;
    let mut completed = 0;
    for project in &payload.projects {
        for tab in &project.tabs {
            if tab.browser != "shell" {
                continue;
            }
            let status = format!("{:?}", tab.status).to_lowercase();
            if status.contains("completed") {
                completed += 1;
            }
            // A2: no captured terminal output anywhere in the surfaced
            // context/title.
            assert!(
                !tab.title.contains(secret) && !tab.context_snippet.contains(secret),
                "terminal output is never persisted (M56 A2)"
            );
        }
    }
    assert!(completed >= 1, "the completed run surfaces");
    Ok(())
}

/// The hook entry is a silent no-op without a daemon (M56 A2 contract).
#[test]
fn run_wrapper_is_a_clean_skip_without_a_daemon() -> anyhow::Result<()> {
    let absent = std::env::temp_dir().join("braid-m56-no-such-socket.sock");
    let _ = std::fs::remove_file(&absent);
    let report =
        map_codex_notify(r#"{"type":"agent-turn-complete","thread-id":"t1","cwd":"/tmp"}"#)?
            .ok_or_else(|| anyhow::anyhow!("maps"))?;
    let outcome = braid_cli::cli_agents::SessionReport::deliver(&absent, &report);
    assert!(!outcome.delivered());
    assert!(matches!(outcome, HookOutcome::Skipped));
    Ok(())
}

/// **M153 T2** (`docs/milestones/M153.md` — "optional auto-worktree for
/// new CLI sessions"): `braid run --worktree` creates a disposable
/// `braid/cli/…` worktree off the session's repository and runs the
/// command inside it — the user's checkout gains nothing and the run's
/// exit code still propagates.
#[test]
fn run_wrapper_worktree_isolates_the_turn() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .map(|out| out.status.success())
                .unwrap_or(false)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "ci@contextbraid.dev"]);
    git(&["config", "user.name", "CI"]);
    std::fs::write(repo.join("a.txt"), "seed\n")?;
    git(&["add", "."]);
    git(&["commit", "-m", "feat: seed"]);

    // Run from inside the repository, writing to an isolated worktree. No
    // daemon: the reports skip silently (the hooks contract) and the exit
    // code still propagates. The cwd change is process-global — the guard
    // serializes it against the cwd-sensitive M56 test.
    let _cwd = CWD_GUARD.lock().expect("cwd guard");
    std::env::set_current_dir(&repo)?;
    let code = run_wrapped(
        &[
            "sh".to_string(),
            "-c".to_string(),
            "echo written-by-agent > agent-output.txt".to_string(),
        ],
        std::path::Path::new("/absent/braid-m153.sock"),
        true,
    )?;
    drop(_cwd);
    assert_eq!(code, 0, "the child exit code propagates");

    // A disposable worktree exists under the braid/cli branch namespace.
    let worktrees = braid_git::worktrees::list_worktrees(&repo)?;
    let cli_tree = worktrees
        .iter()
        .find(|tree| tree.branch.starts_with("braid/cli/"))
        .expect("the run created a braid/cli worktree");
    let output = cli_tree.path.join("agent-output.txt");
    assert!(output.exists(), "the agent wrote inside the worktree");

    // A1: the user's checkout is untouched — no new files, no dirty tree.
    let status = std::process::Command::new("git")
        .args(["status", "--porcelain=v1"])
        .current_dir(&repo)
        .output()?;
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "the user's working tree stays clean"
    );
    Ok(())
}
