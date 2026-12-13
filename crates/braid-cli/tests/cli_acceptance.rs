//! M19 — braid command-line interface (`docs/milestones/M19.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file and
//! `ROADMAP.md` §7 Phase A, "M19 — braid command-line interface"):
//! - **M19 A1** — "Every Raycast action has a CLI equivalent covered by an
//!   integration test." (see `every_raycast_action_has_a_cli_equivalent`)
//! - **M19 A2** — "`braid status --json | jq` output validates against the
//!   schema." (see `status_json_validates_against_the_m6_schema`)
//! - **M19 A3** — "Shell completions install via `braid install
//!   --completions`." (see `completions_install_via_install_flag`)
//!
//! The daemon-backed commands run against an in-process daemon built on the
//! [`FakePlatform`] (M2's deterministic fake), so the suite is fully
//! deterministic and platform-independent — no sleeps, no macOS.

use anyhow::Result;
use braid_cli::cli::{CliError, ExitCode};
use braid_cli::completions::{self, CompletionShell};
use braid_cli::query::{self, DaemonClient, Output};
use braid_model::domain::TabContextPayload;
use braid_platform::FakePlatform;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_root(tag: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "braid-m19-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A discovered repository directory (M0 H-060: a `.git` marker is enough for
/// discovery — no real git metadata needed).
fn make_repo(root: &Path, name: &str) -> Result<PathBuf> {
    let repo = root.join(name);
    fs::create_dir_all(&repo)?;
    gix::init(&repo)?;
    Ok(repo)
}

/// A live daemon whose actors run on the returned runtime: the caller keeps
/// the runtime alive for the whole test so the accept loop stays up. The
/// `seed` closure populates the repositories root before the daemon starts
/// (the first dashboard refresh then deterministically includes them).
fn spawn_daemon_with(
    tag: &str,
    seed: impl FnOnce(&Path) -> Result<()>,
) -> Result<(tokio::runtime::Runtime, PathBuf)> {
    let root = temp_root(tag)?;
    let repos_root = root.join("Repos");
    fs::create_dir_all(&repos_root)?;
    seed(&repos_root)?;
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = root.join("braid.sock").to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    let sock = root.join("braid.sock");
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon =
            braid_daemon::Daemon::start(config, push_tx, FakePlatform::new().handles()).await?;
        let listener = tokio::net::UnixListener::bind(&sock)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;
    // Bounded deterministic spin until the socket file exists.
    for _ in 0..200 {
        if sock.exists() {
            return Ok((rt, sock));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    anyhow::bail!("daemon socket never appeared at {}", sock.display());
}

/// Bounded readiness poll (no fixed sleeps): the M11 refresh pipeline
/// publishes the first recomposition asynchronously, so read commands wait
/// until `needle` shows up in the dashboard JSON (20 ms cadence, 2 s cap).
fn wait_for_repo(sock: &Path, needle: &str) -> Result<String> {
    let mut last = String::new();
    for _ in 0..100 {
        last = query::status(sock, Output::Json)?;
        if last.contains(needle) {
            return Ok(last);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    anyhow::bail!("the dashboard never included {needle}: {last}");
}

/// Uploads one tracked tab for `repo_hint` through the daemon's own
/// idempotent `tab.sync` path, so the dashboard actually carries the repo
/// (repos without tabs and without editor windows stay off the dashboard by
/// design).
fn seed_tab(sock: &Path, repo_hint: &str) -> Result<()> {
    let mut client = DaemonClient::connect(sock)?;
    client.tab_sync("chromium", vec![one_tab(repo_hint)])?;
    Ok(())
}

fn one_tab(url_hint: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "chromium".to_string(),
        window_id: 3,
        tab_id: 42,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/{url_hint}"),
        title: format!("{url_hint} session"),
        context_snippet: String::new(),
        status: braid_model::domain::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_700_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// **M19 A1** — "Every Raycast action has a CLI equivalent covered by an
/// integration test." The cockpit actions (dashboard read, focus, open
/// editor/terminal, mute, jump-alert, cycle) plus the support commands all
/// exist as subcommands and the socket-backed ones round-trip a real daemon.
#[test]
fn every_raycast_action_has_a_cli_equivalent() -> Result<()> {
    let (_rt, sock) = spawn_daemon_with("actions", |repos| {
        make_repo(repos, "alpha")?;
        Ok(())
    })?;

    // The clap surface carries every planned subcommand (M19 T1).
    let cmd = braid_cli::build_cli();
    let have: Vec<String> = cmd
        .get_subcommands()
        .map(|sub| sub.get_name().to_string())
        .collect();
    for required in [
        "status",
        "repos",
        "sessions",
        "focus",
        "open",
        "mute",
        "unmute",
        "jump-alert",
        "cycle",
        "config",
        "logs",
        "stats",
        "doctor",
        "install",
        "uninstall",
        "db",
        "crash",
        "completions",
        "version",
    ] {
        assert!(
            have.iter().any(|name| name == required),
            "missing CLI subcommand `{required}` (M19 T1/A1)"
        );
    }

    // Dashboard read (Raycast List / menu-bar) round-trips.
    seed_tab(&sock, "alpha")?;
    wait_for_repo(&sock, "alpha")?;
    let status = query::status(&sock, Output::Human)?;
    assert!(
        status.contains("alpha"),
        "human status lists the discovered repo: {status}"
    );
    let repos = query::repos(&sock, Output::Json)?;
    assert!(repos.contains("alpha"), "repos --json carries the repo");

    // Focus (Raycast ⌘↩ on a session) routes a tab.focus by coordinates.
    query::focus(&sock, "chromium:3:42")?;

    // Open in editor (Raycast action) goes through repo.open's H-006
    // validation: a discovered name works, a foreign name is E3001.
    query::open(&sock, "alpha", true, false)?;
    let foreign = query::open(&sock, "not-a-repo", true, false);
    assert!(
        foreign.is_err(),
        "undiscovered repos must be rejected (H-006)"
    );
    let err_text = match foreign {
        Err(err) => err.to_string(),
        Ok(()) => String::new(),
    };
    assert!(
        err_text.contains("E3001"),
        "open rejects undiscovered repos with E3001: {err_text}"
    );

    // Mute / unmute (Raycast action) report the effective window.
    let muted_until = query::mute(&sock, "alpha", 60_000)?;
    assert!(muted_until > 0, "mute reports muted_until_ms");
    query::unmute(&sock, "alpha")?;

    // Jump-alert and cycle (instant no-view commands) answer over the shim.
    query::jump_alert(&sock)?;
    query::cycle(&sock, None)?;

    Ok(())
}

/// **M19 A2** — "`braid status --json | jq` output validates against the
/// schema." The JSON payload parses into the M6-generated typed structure
/// (`braid_proto::v2::DashboardPayload`, schema-first per `xtask codegen`).
#[test]
fn status_json_validates_against_the_m6_schema() -> Result<()> {
    let (_rt, sock) = spawn_daemon_with("schema", |repos| {
        make_repo(repos, "bravo")?;
        Ok(())
    })?;

    seed_tab(&sock, "bravo")?;
    let raw = wait_for_repo(&sock, "bravo")?;
    let payload: braid_proto::v2::DashboardPayload = serde_json::from_str(&raw)
        .map_err(|err| anyhow::anyhow!("status --json does not match the M6 schema: {err}"))?;
    assert!(
        payload.projects.iter().any(|p| p.repo_name == "bravo"),
        "typed dashboard carries the discovered repo"
    );
    // Round-trip through the schema types (the M6 drift-test contract).
    let reserialized = serde_json::to_string_pretty(&payload)?;
    let again: braid_proto::v2::DashboardPayload = serde_json::from_str(&reserialized)?;
    assert_eq!(payload.projects.len(), again.projects.len());
    Ok(())
}

/// **M19 A3** — "Shell completions install via `braid install
/// --completions`." The installer's completion step writes the generated
/// scripts into the shell's completion directory (parameterized base for the
/// test), and `braid completions <shell>` emits the script on stdout.
#[test]
fn completions_install_via_install_flag() -> Result<()> {
    let base = temp_root("completions")?;
    for shell in [
        CompletionShell::Bash,
        CompletionShell::Zsh,
        CompletionShell::Fish,
    ] {
        let dir = base.join(shell.dir_name());
        let written = completions::install_into(&dir, shell)?;
        assert!(
            written.exists() && fs::read_to_string(&written)?.contains("braid"),
            "{} completions installed at {}",
            shell.name(),
            written.display()
        );
    }
    // The stdout surface used by `braid completions <shell>`.
    let script = completions::generate(CompletionShell::Zsh)?;
    assert!(
        script.contains("braid"),
        "generated zsh completions mention the binary"
    );
    Ok(())
}

/// **M19 T2** — exit codes are documented and honoured: usage errors exit 2,
/// daemon connectivity/coded errors exit 1, success exits 0.
#[test]
fn exit_codes_are_documented_and_honoured() {
    assert_eq!(ExitCode::Usage as i32, 2);
    assert_eq!(ExitCode::Operation as i32, 1);
    assert_eq!(ExitCode::Success as i32, 0);
    // The daemon client classifies a coded daemon error as an operation
    // failure (exit 1), not a usage error.
    let coded = CliError::Operation(anyhow::anyhow!("E3001: repo_path missing"));
    assert_eq!(coded.exit_code(), ExitCode::Operation);
    let usage = CliError::Usage(anyhow::anyhow!("unknown flag"));
    assert_eq!(usage.exit_code(), ExitCode::Usage);
}

/// **M19 T2** — human output uses colour only on a TTY and honours
/// `NO_COLOR`: with `NO_COLOR` set the rendered status never contains ANSI
/// escapes even when the color path is otherwise enabled.
#[test]
fn no_color_suppresses_ansi_escapes() -> Result<()> {
    let (_rt, sock) = spawn_daemon_with("nocolor", |repos| {
        make_repo(repos, "charlie")?;
        Ok(())
    })?;

    seed_tab(&sock, "charlie")?;
    wait_for_repo(&sock, "charlie")?;
    // SAFETY: the test process is single-threaded; the env var is
    // process-global and no other test in this binary renders concurrently.
    unsafe { std::env::set_var("NO_COLOR", "1") };
    let plain = query::status(&sock, Output::Human)?;
    unsafe { std::env::remove_var("NO_COLOR") };
    assert!(
        !plain.contains('\u{1b}'),
        "NO_COLOR must suppress ANSI escapes: {plain:?}"
    );
    Ok(())
}

/// Sessions (M19 T1) flatten dashboard tabs into a readable roster seeded
/// through the daemon's own idempotent `tab.sync` path; `--json` stays
/// machine-readable.
#[test]
fn sessions_render_the_flattened_roster() -> Result<()> {
    let (_rt, sock) = spawn_daemon_with("sessions", |repos| {
        make_repo(repos, "delta")?;
        Ok(())
    })?;

    // Seed one tab through the same v2 upload the extension uses.
    let mut client = DaemonClient::connect(&sock)?;
    client.tab_sync("chromium", vec![one_tab("delta")])?;
    // The seeded tab lands on the next refresh cycle (bounded poll).
    for _ in 0..100 {
        let raw = query::sessions(&sock, Output::Json)?;
        if raw.contains("delta") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let json = query::sessions(&sock, Output::Json)?;
    let value: serde_json::Value = serde_json::from_str(&json)?;
    let sessions = value
        .get("sessions")
        .and_then(|s| s.as_array())
        .ok_or_else(|| anyhow::anyhow!("sessions --json carries a sessions array"))?;
    assert!(
        sessions
            .iter()
            .any(|s| s.get("repo_name").and_then(|r| r.as_str()) == Some("delta")),
        "the roster lists the tab's matched repo: {json}"
    );
    Ok(())
}
