//! M129 slice 5 (`docs/milestones/M129.md`) — the moderator's seed step,
//! pinned end-to-end. The protocol's session script
//! (`docs/usability/protocol.md` §session script) defines the start states
//! the moderated sessions measure against:
//!
//! > | T2 | Find the agent that needs attention: … | **Daemon seeded with
//! > 3 tabs, one `needs_attention`** | …
//! > | T3 | Apply the result: pin the matched repo … | **The seeded repo
//! > visible in the cockpit** | …
//!
//! The seeder (`scripts/usability/seed-session-state.sh`) provisions those
//! states through the **real seams** — `braid agent report` over the M54
//! ASP wire and `braid repos add` over the M66 pin seam — and then
//! verifies what the cockpit actually shows before it exits, so a
//! moderator never runs a session against a start state that is not real.
//! This suite drives the real script with bash against an in-process
//! daemon over a real `AF_UNIX` socket and reads the state back through
//! the real `braid sessions --json` / `braid repos --json` binary.

use anyhow::{Context, Result, bail, ensure};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

/// The seeder the suite pins (the repo root: `crates/braid-cli` → up two).
fn seed_script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("scripts")
        .join("usability")
        .join("seed-session-state.sh")
}

/// The in-process daemon + scratch environment the seeder runs against.
struct Harness {
    /// The scratch run dir (the daemon's socket lives here).
    run_dir: PathBuf,
    /// A config path that does not exist, so the binary resolves the
    /// default socket inside `run_dir`.
    absent_config: PathBuf,
    socket: PathBuf,
    /// The scratch repository the seeder pins (a real `.git` — the M66
    /// pin seam only accepts trackable repositories).
    repo: PathBuf,
    platform: FakePlatform,
    /// The async runtime the daemon's actors run on; dropped last.
    _runtime: tokio::runtime::Runtime,
}

impl Harness {
    /// Starts an in-process daemon on the deterministic [`FakePlatform`]
    /// (the M54 conformance harness shape, shared with `asp_examples.rs`).
    fn start(tag: &str) -> Result<Self> {
        let root =
            std::env::temp_dir().join(format!("braid-m129-seed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let repo = root.join("study-repo");
        std::fs::create_dir_all(&repo)?;
        gix::init(&repo).context("initializing the scratch repository")?;
        let socket = root.join("braid.sock");
        let platform = FakePlatform::new();
        let mut config = braid_model::BraidConfig::default();
        config.daemon.socket_path = socket.to_string_lossy().into_owned();
        config.repos.root_dir = root.to_string_lossy().into_owned();
        // The seeded sessions report once each; the working-window
        // confirmation must not gate a one-shot report.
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
        let config_file = root.join("absent-config.toml");
        let harness = Self {
            run_dir: root,
            absent_config: config_file,
            socket,
            repo,
            platform,
            _runtime: runtime,
        };
        let socket = harness.socket.clone();
        Self::wait_for(|| socket.exists(), "the daemon socket to appear")?;
        Ok(harness)
    }

    /// The env the seeder and the verification binary share: the run dir
    /// decides the socket, the absent config keeps the default resolution.
    fn child_env(&self, command: &mut Command) {
        command
            .env("CONTEXT_BRAID_RUN_DIR", &self.run_dir)
            .env("CONTEXT_BRAID_CONFIG_FILE", &self.absent_config)
            .env("BRAID_BIN", env!("CARGO_BIN_EXE_braid"));
    }

    /// Bounded spin until `pred` holds (no fixed sleeps — M24's
    /// determinism bar).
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
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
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

    /// The parsed `braid repos --json` workspace list (the real binary).
    fn repos(&self) -> Result<serde_json::Value> {
        let (code, stdout, stderr) = self.braid(&["repos", "--json"])?;
        ensure!(
            code == 0,
            "`braid repos --json` failed (exit {code}): {stderr}"
        );
        serde_json::from_str(&stdout)
            .with_context(|| format!("parsing the workspace list: {stdout}"))
    }

    /// Bounded spin until the cockpit shows exactly `sessions` sessions
    /// with exactly `attention` needing attention (the M38 machine and the
    /// snapshot refresh settle asynchronously).
    fn wait_for_start_state(&self, sessions: usize, attention: usize) -> Result<()> {
        Self::wait_for(
            || {
                self.sessions().is_ok_and(|roster| {
                    let empty = Vec::new();
                    let rows = roster
                        .get("sessions")
                        .and_then(serde_json::Value::as_array)
                        .unwrap_or(&empty);
                    rows.len() == sessions
                        && rows
                            .iter()
                            .filter(|row| {
                                row.get("status").and_then(serde_json::Value::as_str)
                                    == Some("needs-attention")
                            })
                            .count()
                            == attention
                })
            },
            &format!("the start state ({sessions} sessions, {attention} needing attention)"),
        )
    }

    /// One seeder invocation through bash with the harness env.
    fn seed(&self, extra_args: &[&str]) -> Result<Output> {
        let mut command = Command::new("bash");
        self.child_env(&mut command);
        let repo = self.repo.to_string_lossy().into_owned();
        command
            .arg(seed_script())
            .arg("--socket")
            .arg(&self.socket)
            .arg("--repo")
            .arg(&repo)
            .args(extra_args);
        command.output().context("running seed-session-state.sh")
    }
}

/// Decodes a child's output into (exit code, stdout, stderr).
fn ran(out: &Output) -> (i32, String, String) {
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// **T2 start state** — the seeder provisions the protocol's cockpit
/// exactly: three tracked agent sessions, exactly one `needs_attention`.
#[test]
fn the_seed_script_provisions_the_protocol_start_state() -> Result<()> {
    let h = Harness::start("start-state")?;
    ensure!(
        seed_script().is_file(),
        "the seeder {} must exist (M129 T1's run leg)",
        seed_script().display()
    );
    let out = h.seed(&[])?;
    let (code, stdout, stderr) = ran(&out);
    ensure!(code == 0, "the seeder exits 0: {stderr}{stdout}");

    // T2: "Daemon seeded with 3 tabs, one needs_attention" — read back
    // through the real binary.
    h.wait_for_start_state(3, 1)?;
    let roster = h.sessions()?;
    let rows = roster
        .get("sessions")
        .and_then(serde_json::Value::as_array)
        .context("the roster carries a sessions array")?;
    let browsers: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("browser").and_then(serde_json::Value::as_str))
        .collect();
    ensure!(
        browsers.len() == 3,
        "the cockpit tracks exactly three seeded sessions: {browsers:?}"
    );
    let attention = rows
        .iter()
        .filter(|row| {
            row.get("status").and_then(serde_json::Value::as_str) == Some("needs-attention")
        })
        .count();
    ensure!(
        attention == 1,
        "exactly one seeded session needs attention, got {attention}: {rows:?}"
    );

    // T3: "The seeded repo visible in the cockpit" — the pin seam landed.
    let repos = h.repos()?;
    // The daemon reports the canonical path (`/private/tmp/...` on macOS for
    // a `/tmp/...` fixture).
    let repo_path = h
        .repo
        .canonicalize()
        .unwrap_or_else(|_| h.repo.clone())
        .to_string_lossy()
        .into_owned();
    let empty = Vec::new();
    let listed = repos.as_array().unwrap_or(&empty).iter().any(|project| {
        project.get("repo_path").and_then(serde_json::Value::as_str) == Some(repo_path.as_str())
    });
    ensure!(
        listed,
        "the seeded repository is visible in the cockpit: {repos}"
    );
    Ok(())
}

/// **Idempotent re-seed (INV-14's spirit)** — a moderator who re-runs the
/// seeder (after a fix, or to restore the start state) lands the same
/// start state, not a duplicate crowd: the stable session ids refresh the
/// same three sessions.
#[test]
fn the_seed_script_is_idempotent_on_a_seeded_daemon() -> Result<()> {
    let h = Harness::start("idempotent")?;
    let out = h.seed(&[])?;
    let (code, _stdout, stderr) = ran(&out);
    ensure!(code == 0, "the first seed exits 0: {stderr}");
    h.wait_for_start_state(3, 1)?;
    h.platform.clock.advance(2_000);
    let out = h.seed(&[])?;
    let (code, _stdout, stderr) = ran(&out);
    ensure!(code == 0, "the re-seed exits 0: {stderr}");
    h.wait_for_start_state(3, 1)?;
    Ok(())
}

/// **Fail-closed** — against an absent daemon the seeder refuses loudly
/// with the remedy (an operator tool, unlike the M54 helpers' silent
/// no-op: a moderator must never run a session against a start state
/// that is not real).
#[test]
fn the_seed_script_fails_closed_without_a_daemon() -> Result<()> {
    let h = Harness::start("no-daemon")?;
    let _ = std::fs::remove_file(&h.socket);
    let out = h.seed(&[])?;
    let (code, stdout, stderr) = ran(&out);
    ensure!(
        code != 0,
        "the seeder refuses to fake a start state: {stdout}"
    );
    ensure!(
        stderr.contains("daemon") || stderr.contains("socket"),
        "the refusal names the remedy (start the daemon): {stderr}"
    );
    Ok(())
}
