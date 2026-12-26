//! M54 (`docs/milestones/M54.md`) T1/T2 — the published ASP reference
//! helpers, pinned end-to-end through the **real seams**. The milestone's
//! task lines, quoted verbatim:
//!
//! > **T1.** Specify ASP v1 (…), publish JSON Schema and examples in
//! > bash/Python/Node.
//! > **T2.** Implement `braid agent report …` (CLI), a `braid-asp`
//! > Unix-socket method, and shell helpers that become no-ops when the
//! > daemon is absent.
//!
//! The helpers (`examples/asp/asp-report.sh|py|js`) are the reference
//! implementations `docs/asp.md` §6 promises — the exact five-line script
//! A1 cites — and the shell helpers the M129 moderator kit composes
//! (`scripts/usability/seed-session-state.sh`). Every test here drives the
//! real helper file with the real interpreter against an in-process daemon
//! over a real `AF_UNIX` socket, then reads the cockpit back through the
//! real `braid sessions --json` binary — no fixture copy of either side.

use anyhow::{Context, Result, bail, ensure};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

/// The repo root (`crates/braid-cli` → the workspace root), where the
/// published helpers live.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// One published helper under `examples/asp/`.
fn helper(name: &str) -> PathBuf {
    repo_root().join("examples").join("asp").join(name)
}

/// The in-process daemon + scratch environment the helpers run against.
struct Harness {
    /// The scratch run dir: the daemon's socket plus every helper's
    /// `CONTEXT_BRAID_RUN_DIR` (the one socket-resolution override the
    /// helpers and the binary share).
    run_dir: PathBuf,
    /// A config path that does not exist, so the binary resolves the
    /// default socket inside `run_dir` (the helpers share the override).
    absent_config: PathBuf,
    socket: PathBuf,
    /// The discovered repository the reports point at (the location hint
    /// needs a real `.git` — the M53 resolver seam).
    repo: PathBuf,
    platform: FakePlatform,
    /// The async runtime the daemon's actors run on; dropped last.
    _runtime: tokio::runtime::Runtime,
}

impl Harness {
    /// Starts an in-process daemon on the deterministic [`FakePlatform`]
    /// bound to a scratch socket (the M54 conformance harness shape).
    fn start(tag: &str) -> Result<Self> {
        let root =
            std::env::temp_dir().join(format!("braid-m54-helpers-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let repo = root.join("seed-repo");
        std::fs::create_dir_all(&repo)?;
        gix::init(&repo).context("initializing the scratch repository")?;
        let socket = root.join("braid.sock");
        let platform = FakePlatform::new();
        let mut config = braid_model::BraidConfig::default();
        config.daemon.socket_path = socket.to_string_lossy().into_owned();
        config.repos.root_dir = root.to_string_lossy().into_owned();
        // The helper sequence holds each state for one report; the
        // working-window confirmation must not gate it (the conformance
        // harness zeroes the same knob).
        config.notifications.min_working_ms = 0;
        let runtime = tokio::runtime::Runtime::new().context("building the test runtime")?;
        runtime.block_on(async {
            let (push_tx, _) = tokio::sync::broadcast::channel(16);
            let daemon = braid_daemon::Daemon::start(config, push_tx, platform.handles()).await?;
            let listener = tokio::net::UnixListener::bind(&socket)?;
            let registry = daemon.registry.clone();
            tokio::spawn(async move {
                let _ = braid_daemon::server::serve(listener, registry).await;
            });
            Ok::<(), anyhow::Error>(())
        })?;
        // A config file that does not exist: the binary then resolves the
        // default socket inside `CONTEXT_BRAID_RUN_DIR`, exactly like the
        // helpers do.
        let config_file = root.join("absent-config.toml");
        let harness = Self {
            run_dir: root,
            absent_config: config_file,
            socket,
            repo,
            platform,
            _runtime: runtime,
        };
        harness.wait_for_socket()?;
        Ok(harness)
    }

    /// The env every child (helper or binary) shares: the run dir decides
    /// the socket; the absent config file keeps the default resolution; the
    /// shell helper finds the freshly built `braid` through `BRAID_BIN`.
    fn child_env(&self, command: &mut Command) {
        command
            .env("CONTEXT_BRAID_RUN_DIR", &self.run_dir)
            .env("CONTEXT_BRAID_CONFIG_FILE", &self.absent_config)
            .env("BRAID_BIN", env!("CARGO_BIN_EXE_braid"));
    }

    fn wait_for_socket(&self) -> Result<()> {
        let socket = self.socket.clone();
        Self::wait_for(|| socket.exists(), "the daemon socket to appear")
    }

    /// Bounded spin until `pred` holds (no fixed sleeps — M24's
    /// determinism bar). Errors instead of panicking so the failure names
    /// what never became true.
    fn wait_for(mut pred: impl FnMut() -> bool, what: &str) -> Result<()> {
        for _ in 0..1500 {
            if pred() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("timeout waiting for {what}")
    }

    /// Runs the real `braid` binary with the harness env and returns
    /// (exit code, stdout, stderr).
    fn braid(&self, args: &[&str]) -> Result<(i32, String, String)> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_braid"));
        self.child_env(&mut command);
        let out = command
            .args(args)
            .output()
            .context("spawning the real braid binary")?;
        Ok(decode(&out))
    }

    /// The parsed `braid sessions --json` roster (the real binary).
    fn sessions(&self) -> Result<serde_json::Value> {
        let (code, stdout, stderr) = self.braid(&["sessions", "--json"])?;
        ensure!(
            code == 0,
            "`braid sessions --json` failed (exit {code}): {stderr}"
        );
        serde_json::from_str(&stdout)
            .with_context(|| format!("parsing the session roster: {stdout}"))
    }

    /// The current status string the cockpit shows for the session
    /// reported under `browser` (the agent id is the tab's browser).
    fn status_of(&self, browser: &str) -> Option<String> {
        let roster = self.sessions().ok()?;
        roster
            .get("sessions")?
            .as_array()?
            .iter()
            .find(|row| row.get("browser").and_then(serde_json::Value::as_str) == Some(browser))
            .and_then(|row| {
                row.get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
    }

    /// Bounded spin until the session reported under `browser` shows
    /// `status` in the cockpit (the M38 machine settles asynchronously).
    fn wait_status(&self, browser: &str, status: &str) -> Result<()> {
        Self::wait_for(
            || self.status_of(browser).is_some_and(|seen| seen == status),
            &format!("{browser} to show {status} in the cockpit"),
        )
    }

    /// One shell-helper invocation through bash (the interpreter the
    /// helpers publish for).
    fn sh(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new("bash");
        self.child_env(&mut command);
        command.arg(helper("asp-report.sh")).args(args);
        command.output().context("running asp-report.sh")
    }

    /// One Python-helper invocation (stdlib only — `docs/asp.md` §6).
    fn py(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new("python3");
        self.child_env(&mut command);
        command.arg(helper("asp-report.py")).args(args);
        command.output().context("running asp-report.py")
    }

    /// One Node-helper invocation (stdlib only — `docs/asp.md` §6).
    fn js(&self, args: &[&str]) -> Result<Output> {
        let mut command = Command::new("node");
        self.child_env(&mut command);
        command.arg(helper("asp-report.js")).args(args);
        command.output().context("running asp-report.js")
    }
}

/// Decodes a child's output into (exit code, stdout, stderr).
fn decode(out: &Output) -> (i32, String, String) {
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// ---------------------------------------------------------------------------
// M54 A1 — the docs/asp.md §6 five-line script, through the real helper.
// The state sequence follows the spec; the last line's outcome is the
// machine's documented one: completion evidence never displaces
// `needs_attention` (docs/asp.md §4; the M38 vectors).

/// **M54 A1** — "A 5-line shell script drives a session through all states
/// and is visible in the cockpit and notifications." The five lines are the
/// exact §6 script; every state is asserted through the real cockpit JSON.
#[test]
fn the_shell_helper_drives_the_five_line_sequence() -> Result<()> {
    let h = Harness::start("sh-five-line")?;
    let script = helper("asp-report.sh");
    ensure!(
        script.is_file(),
        "the published helper {} must exist (M54 T1: examples in bash)",
        script.display()
    );

    // Line 1: `asp-report.sh working claude-code demo-1 "$PWD" "refactoring auth"`
    let (code, stdout, stderr) = decode(&h.sh(&[
        "working",
        "claude-code",
        "demo-1",
        h.repo.to_string_lossy().as_ref(),
        "refactoring auth",
    ])?);
    ensure!(code == 0, "line 1 (working) exits 0: {stderr}{stdout}");
    h.wait_status("claude-code", "working")?;

    // Line 2: idle (a lower-precedence transition — the hold window the
    // test advances in fake time between reports, exactly like the
    // conformance suite).
    h.platform.clock.advance(2_000);
    let (code, stdout, stderr) = decode(&h.sh(&["idle", "claude-code", "demo-1"])?);
    ensure!(code == 0, "line 2 (idle) exits 0: {stderr}{stdout}");
    h.wait_status("claude-code", "idle")?;

    // Line 3: back to working (higher precedence — applies immediately).
    h.platform.clock.advance(2_000);
    let (code, stdout, stderr) = decode(&h.sh(&["working", "claude-code", "demo-1"])?);
    ensure!(code == 0, "line 3 (working) exits 0: {stderr}{stdout}");
    h.wait_status("claude-code", "working")?;

    // Line 4: needs_attention with the spec's title — the payload the
    // user sees as a notification.
    h.platform.clock.advance(2_000);
    let (code, stdout, stderr) = decode(&h.sh(&[
        "needs_attention",
        "claude-code",
        "demo-1",
        "",
        "needs permission to run tests",
    ])?);
    ensure!(
        code == 0,
        "line 4 (needs_attention) exits 0: {stderr}{stdout}"
    );
    h.wait_status("claude-code", "needs-attention")?;

    // Line 5: completed — the machine records it as resolved-by-resumption
    // and the attention holds (docs/asp.md §4), so the honest assertion is
    // the held state, not a silent status flip.
    h.platform.clock.advance(2_000);
    let (code, stdout, stderr) = decode(&h.sh(&["completed", "claude-code", "demo-1"])?);
    ensure!(code == 0, "line 5 (completed) exits 0: {stderr}{stdout}");
    h.wait_status("claude-code", "needs-attention")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T1 — the same contract in Python and Node (stdlib only). Each helper
// speaks the v2 protocol natively (session.open + asp.report) and lands a
// session the cockpit shows.

/// **M54 T1** — "examples in … Python": the stdlib helper lands a session
/// the cockpit shows, over the real socket.
#[test]
fn the_python_helper_reports_a_session_the_cockpit_shows() -> Result<()> {
    let h = Harness::start("py-report")?;
    let (code, stdout, stderr) = decode(&h.py(&[
        "working",
        "aider",
        "py-1",
        h.repo.to_string_lossy().as_ref(),
        "porting the parser",
    ])?);
    ensure!(code == 0, "the Python helper exits 0: {stderr}{stdout}");
    h.wait_status("aider", "working")?;
    Ok(())
}

/// **M54 T1** — "examples in … Node": the stdlib helper lands a session
/// the cockpit shows, over the real socket.
#[test]
fn the_node_helper_reports_a_session_the_cockpit_shows() -> Result<()> {
    let h = Harness::start("js-report")?;
    let (code, stdout, stderr) = decode(&h.js(&[
        "needs_attention",
        "goose",
        "js-1",
        h.repo.to_string_lossy().as_ref(),
        "needs the API key",
    ])?);
    ensure!(code == 0, "the Node helper exits 0: {stderr}{stdout}");
    h.wait_status("goose", "needs-attention")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T2 — "shell helpers that become no-ops when the daemon is absent": a
// hook or script calling them outside a running cockpit must never break.
// Argument validation stays loud — only the daemon absence is swallowed.

/// **M54 T2** — all three helpers exit 0, silently, when the daemon is
/// absent (the socket file does not exist).
#[test]
fn the_helpers_are_silent_noops_without_a_daemon() -> Result<()> {
    let h = Harness::start("no-daemon")?;
    let _ = std::fs::remove_file(&h.socket);
    for (name, out) in [
        ("asp-report.sh", h.sh(&["working", "claude-code", "x"])?),
        ("asp-report.py", h.py(&["working", "claude-code", "x"])?),
        ("asp-report.js", h.js(&["working", "claude-code", "x"])?),
    ] {
        let (code, stdout, stderr) = decode(&out);
        ensure!(
            code == 0 && stdout.is_empty() && stderr.is_empty(),
            "{name} must no-op silently without a daemon, got exit {code}: {stdout}{stderr}"
        );
    }
    Ok(())
}

/// An unknown state is a usage error naming the vocabulary — the helper
/// validates its argv before touching the daemon, so a typo is never
/// swallowed as a no-op.
#[test]
fn the_helpers_reject_an_unknown_state_loudly() -> Result<()> {
    let h = Harness::start("bad-state")?;
    for out in [
        h.sh(&["flying", "claude-code", "x"])?,
        h.py(&["flying", "claude-code", "x"])?,
        h.js(&["flying", "claude-code", "x"])?,
    ] {
        let (code, _stdout, stderr) = decode(&out);
        ensure!(code == 2, "an unknown state is a usage error: {stderr}");
        for state in ["working", "needs_attention", "completed", "idle"] {
            ensure!(
                stderr.contains(state),
                "the usage error names the state {state}: {stderr}"
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The no-op contract's exact boundary: the daemon-unreachable coded error
// (E1005) is swallowed; every other daemon answer is not.

/// A daemon that IS reachable but refuses the report (here: the report
/// burst budget exceeded with a flood of reports) surfaces as a failure —
/// the no-op is only for the absent daemon.
#[test]
fn a_refused_report_is_not_a_noop() -> Result<()> {
    let h = Harness::start("refused")?;
    // The spec's per-uid burst budget is 30 reports (docs/asp.md §5); the
    // 31st is refused with E4005 and the helper must surface it.
    let mut last = None;
    for index in 0..31 {
        let session = format!("burst-{index}");
        last = Some(h.sh(&["working", "claude-code", &session])?);
    }
    let (code, _stdout, stderr) = decode(&last.expect("the flood ran"));
    ensure!(
        code != 0,
        "a refused report is a failure, not a no-op: {stderr}"
    );
    Ok(())
}
