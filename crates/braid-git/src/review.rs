//! The M142 review-and-test loop (`docs/milestones/M142.md`): after an
//! artifact applies into its isolated worktree, run the project's checks
//! **in that worktree** and report the result as a status on the
//! artifact — "Did the agent's change even build?" is the first question
//! after applying.
//!
//! > **T1.** Detect test/lint/build commands (package scripts, Makefile,
//! > Cargo, `just`), allow per-repo configuration; run in the worktree
//! > with timeouts, resource limits, env scrubbing; stream logs with ANSI
//! > handling.
//! > **T2.** Results model: pass/fail/time/failing tests summary; keep
//! > logs bounded; link to failures.
//! > **T3.** Trigger options: manual, on apply, on artifact received
//! > (if opted in). The manual/on-apply triggers live in the CLI; the
//! > daemon opt-in rides the M177 event bus (`braid_daemon::
//! > review_triggers`).
//!
//! ## Trust boundary (INV-11)
//!
//! The detected/configured commands are the **user's own repository
//! content** — the same trust level as the `Makefile`/`package.json`
//! scripts the user already runs. They execute as direct argv (never a
//! shell interpolation), in the isolated worktree the artifact applied
//! into, under the scrubbed-env tier below. Nothing the *artifact*
//! carries can add commands: detection reads only files the checkout
//! already had, and the artifact's bytes are data (the apply pipeline
//! never executes them).
//!
//! ## The scrubbed-env subprocess tier (A2)
//!
//! Every step runs under the same tier the M82 safe operations use
//! (`safe_ops_exec::run_git`): `env_clear`, then only the variables a
//! toolchain legitimately needs ride along — `PATH`, `HOME`, `TMPDIR`,
//! `LANG`, `LC_ALL` — plus `TERM=dumb` (tools stop styling) and
//! `GIT_TERMINAL_PROMPT=0` (a step can never hang on a credential
//! question). Every caller variable — including any hostile `GIT_DIR` /
//! credential override — is dropped, so a run "cannot access secrets
//! from the user's environment by default" (M142 A2); the stricter M154
//! sandbox tiers upgrade this later, they never replace it by default.
//!
//! ## Resource limits (T1, INV-13)
//!
//! Each step carries a wall-clock deadline (killed on overrun), and its
//! captured log is capped at [`ReviewOptions::max_log_bytes`] — the
//! truncation is recorded in the report, never silent. The loop is
//! fail-fast: the detected order is build → lint → test, and the first
//! failing step stops the run (a broken build never pays for the suite).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::sandbox::{self, PreparedSandbox, SandboxFacts, SandboxPolicy};

/// The per-repo configuration file (T1 "allow per-repo configuration").
/// TOML with a `[commands]` table; values are argv arrays — the program
/// plus its arguments, run directly (no shell, INV-11).
pub const REVIEW_CONFIG_FILE: &str = ".braid-review.toml";

/// The default per-step deadline (T1 "timeouts"): long enough for a
/// workspace test run, short enough that a hung step cannot wedge the
/// review.
pub const DEFAULT_STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// The default log cap (INV-13: bounded).
pub const DEFAULT_LOG_BYTES: usize = 64 * 1024;

/// The env allowlist the scrubbed tier keeps (the safe-operations tier's
/// set: the variables git and the common toolchains legitimately need).
const ENV_ALLOWLIST: [&str; 5] = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

/// The failure markers the excerpt scanner looks for (T2 "failing tests
/// summary"). Ordered by specificity; the first line carrying any marker
/// opens the excerpt.
const FAILURE_MARKERS: [&str; 9] = [
    "error:",
    "error[",
    "FAILED",
    "FAIL:",
    "assertion",
    "panicked at",
    "test result: FAILED",
    "✗",
    "fatal:",
];

/// One review command: the label the report renders plus the argv to run
/// (T2: the step identity; INV-11: argv, never a shell string).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCommand {
    /// The step label ("build" / "lint" / "test", or a configured name).
    pub label: String,
    /// The program to execute (resolved through `PATH` by the OS).
    pub program: String,
    /// The arguments passed verbatim.
    pub args: Vec<String>,
}

/// Where a detected plan came from (the report's provenance line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPlan {
    /// The ordered steps (build → lint → test).
    pub steps: Vec<ReviewCommand>,
    /// The human-readable sources the detection read (e.g. `Cargo.toml`,
    /// `.braid-review.toml`); empty when nothing matched.
    pub source_labels: Vec<String>,
}

/// One step's outcome (T2's per-command result).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// Exit status 0.
    Passed,
    /// Non-zero exit (or killed after a failure exit had been observed).
    Failed,
    /// The deadline elapsed and the process was killed.
    Timeout,
    /// The program could not launch (missing binary, IO error).
    LaunchError,
}

impl StepStatus {
    /// The store/wire vocabulary (T2).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::LaunchError => "launch_error",
        }
    }
}

/// The whole loop's verdict (T2: "show results as a status").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Every step passed.
    Passed,
    /// At least one step failed (or timed out).
    Failed,
    /// No commands were detected/configured — honest absence, never a
    /// silent pass (INV-15).
    NoCommands,
}

impl ReviewStatus {
    /// The store/wire vocabulary (T2; the store record stores these).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NoCommands => "no_commands",
        }
    }
}

/// One step's full result (T2: "pass/fail/time/failing tests summary;
/// keep logs bounded").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepResult {
    /// The step label.
    pub label: String,
    /// The program that ran (the excerpt's provenance).
    pub program: String,
    /// The outcome.
    pub status: StepStatus,
    /// The exit code when the process exited on its own.
    pub exit_code: Option<i32>,
    /// Wall-clock cost of the step.
    pub duration_ms: u64,
    /// The ANSI-stripped, bounded log (INV-13).
    pub log: String,
    /// M154 T3: the sandbox facts the step ran under (`None` when no
    /// sandbox policy was in force — the step ran bare scrubbed-env).
    pub sandbox: Option<SandboxFacts>,
}

/// The loop's report (T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReport {
    /// The overall verdict.
    pub status: ReviewStatus,
    /// The steps that ran (fail-fast: steps after the first failure did
    /// not run).
    pub steps: Vec<StepResult>,
    /// Total wall-clock cost of the loop.
    pub duration_ms: u64,
    /// The first failure excerpt — the marker line plus its following
    /// context, ready to render (A1: available at completion, T2: "link
    /// to failures").
    pub first_failure: Option<String>,
}

/// The streamed review events (T1 "stream logs"): labels, log chunks and
/// completions arrive as they happen, so a live UI renders progress
/// instead of a final blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewEvent {
    /// A step started.
    StepStarted {
        /// The step label.
        label: String,
    },
    /// A chunk of ANSI-stripped output arrived.
    StepOutput {
        /// The step label.
        label: String,
        /// The decoded, stripped chunk (may be empty padding).
        chunk: String,
    },
    /// A step settled.
    StepFinished {
        /// The step label.
        label: String,
        /// The outcome.
        status: StepStatus,
        /// The step's wall-clock cost.
        duration_ms: u64,
    },
    /// The whole loop settled.
    Completed {
        /// The overall verdict.
        status: ReviewStatus,
    },
}

/// The loop configuration (T1). `new` pins the defaults; callers tune
/// the deadlines/caps per invocation.
#[derive(Debug, Clone)]
pub struct ReviewOptions<'a> {
    /// Per-step wall-clock deadline (T1 "timeouts").
    pub per_step_timeout: Duration,
    /// Per-step captured-log cap in bytes (INV-13).
    pub max_log_bytes: usize,
    /// The cooperative cancel flag (T3 semantics: the cockpit's stop
    /// button). Checked between steps and in the poll loop.
    pub cancel: &'a AtomicBool,
    /// M154: the per-repo sandbox policy (T2). `None` keeps the bare
    /// scrubbed-env tier the loop always ran under.
    pub sandbox: Option<SandboxPolicy>,
}

impl<'a> ReviewOptions<'a> {
    /// The default options bound to a cancel flag.
    #[must_use]
    pub fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            per_step_timeout: DEFAULT_STEP_TIMEOUT,
            max_log_bytes: DEFAULT_LOG_BYTES,
            cancel,
            sandbox: None,
        }
    }
}

/// The typed review failure (the crate's safe-operations convention:
/// small typed errors the caller renders, not stringly panics).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewError {
    /// The cancel flag fired before the loop finished (T3).
    Cancelled,
    /// The worktree does not exist (an honest refusal, never a
    /// fabricated pass).
    MissingWorktree,
}

impl std::fmt::Display for ReviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "review cancelled by the user"),
            Self::MissingWorktree => {
                write!(f, "review refuses a missing worktree")
            }
        }
    }
}

impl std::error::Error for ReviewError {}

/// **T1** — detects the worktree's check commands. Sources, in order:
/// the per-repo [`REVIEW_CONFIG_FILE`] override (wins wholesale), then
/// the manifests — `Cargo.toml` (build/test), `package.json` scripts
/// with the runner picked by its lockfile (build/lint/test), `Makefile`
/// (`test` target), `justfile` (`test` recipe).
///
/// Detection reads file *presence and structure* only — nothing is
/// executed here, and no content is copied into the plan beyond the
/// argv the manifests declare.
///
/// # Errors
///
/// [`anyhow::Error`] when the override file exists but does not parse
/// (a malformed config must surface, not silently fall back).
pub fn detect_commands(worktree: &Path) -> Result<DetectedPlan> {
    let config_path = worktree.join(REVIEW_CONFIG_FILE);
    if config_path.is_file() {
        let plan = parse_config(&config_path)
            .with_context(|| format!("parsing {}", config_path.display()))?;
        return Ok(DetectedPlan {
            steps: plan,
            source_labels: vec![REVIEW_CONFIG_FILE.to_string()],
        });
    }

    let mut steps: Vec<ReviewCommand> = Vec::new();
    let mut labels: Vec<String> = Vec::new();

    // Cargo (build → test; lint stays out — clippy is not guaranteed on
    // a user machine, and a missing binary would read as a failure).
    if worktree.join("Cargo.toml").is_file() {
        steps.push(ReviewCommand {
            label: "build".to_string(),
            program: "cargo".to_string(),
            args: vec!["build".to_string()],
        });
        steps.push(ReviewCommand {
            label: "test".to_string(),
            program: "cargo".to_string(),
            args: vec!["test".to_string(), "--quiet".to_string()],
        });
        labels.push("Cargo.toml".to_string());
    }

    // package.json: the runner follows the lockfile (pnpm → yarn → npm).
    let package_json = worktree.join("package.json");
    if package_json.is_file() {
        let script_steps = detect_package_scripts(worktree, &package_json)?;
        if !script_steps.is_empty() {
            labels.push("package.json".to_string());
            steps.extend(script_steps);
        }
    }

    // Makefile: a `test` target (column-anchored so a word like
    // `latest:` never matches).
    let makefile = if worktree.join("Makefile").is_file() {
        Some(worktree.join("Makefile"))
    } else if worktree.join("makefile").is_file() {
        Some(worktree.join("makefile"))
    } else {
        None
    };
    if let Some(makefile) = makefile
        && has_makefile_target(&makefile, "test")
    {
        steps.push(ReviewCommand {
            label: "test".to_string(),
            program: "make".to_string(),
            args: vec!["test".to_string()],
        });
        labels.push("Makefile".to_string());
    }

    // justfile: a `test` recipe.
    let justfile = if worktree.join("justfile").is_file() {
        Some(worktree.join("justfile"))
    } else if worktree.join(".justfile").is_file() {
        Some(worktree.join(".justfile"))
    } else {
        None
    };
    if let Some(justfile) = justfile
        && has_makefile_target(&justfile, "test")
    {
        steps.push(ReviewCommand {
            label: "test".to_string(),
            program: "just".to_string(),
            args: vec!["test".to_string()],
        });
        labels.push("justfile".to_string());
    }

    Ok(DetectedPlan {
        steps,
        source_labels: labels,
    })
}

/// The `[commands]` table of [`REVIEW_CONFIG_FILE`]: every entry is an
/// argv array (`program, args…`), run directly (INV-11: data, no shell).
#[derive(Debug, serde::Deserialize, Default)]
struct ConfigCommands {
    build: Option<Vec<String>>,
    lint: Option<Vec<String>>,
    test: Option<Vec<String>>,
}

/// The file-level shape (`[commands]` only).
#[derive(Debug, serde::Deserialize, Default)]
struct ReviewConfig {
    commands: ConfigCommands,
}

/// Parses the override file into ordered steps (build → lint → test).
fn parse_config(path: &Path) -> Result<Vec<ReviewCommand>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let config: ReviewConfig =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let mut steps = Vec::new();
    for (label, argv) in [
        ("build", &config.commands.build),
        ("lint", &config.commands.lint),
        ("test", &config.commands.test),
    ] {
        if let Some(argv) = argv {
            let Some((program, args)) = argv.split_first() else {
                anyhow::bail!("{}: the {label} command needs a program", path.display());
            };
            if program.trim().is_empty() {
                anyhow::bail!("{}: the {label} command needs a program", path.display());
            }
            steps.push(ReviewCommand {
                label: label.to_string(),
                program: program.clone(),
                args: args.to_vec(),
            });
        }
    }
    Ok(steps)
}

/// The `package.json` shape the detector reads (scripts only; the file
/// is data, never executed here).
#[derive(serde::Deserialize)]
struct PackageJson {
    #[serde(default)]
    scripts: std::collections::BTreeMap<String, String>,
}

/// Detects the package scripts (T1 "package scripts"): the lockfile
/// picks the runner; script order is build → lint → test.
fn detect_package_scripts(worktree: &Path, package_json: &Path) -> Result<Vec<ReviewCommand>> {
    let text = std::fs::read_to_string(package_json)
        .with_context(|| format!("reading {}", package_json.display()))?;
    let package: PackageJson = serde_json::from_str(&text)
        .with_context(|| format!("parsing {}", package_json.display()))?;
    let runner = if worktree.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if worktree.join("yarn.lock").is_file() {
        "yarn"
    } else {
        "npm"
    };
    let mut steps = Vec::new();
    for script in ["build", "lint", "test"] {
        if package.scripts.contains_key(script) {
            steps.push(ReviewCommand {
                label: script.to_string(),
                program: runner.to_string(),
                args: vec!["run".to_string(), script.to_string()],
            });
        }
    }
    Ok(steps)
}

/// Whether `file` declares a `test`-like top-level target/recipe (the
/// Makefile and justfile grammars both anchor names at column zero).
#[must_use]
fn has_makefile_target(file: &Path, target: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    let needle = format!("{target}:");
    text.lines().any(|line| line.starts_with(&needle))
}

/// **T1/T2/A1** — runs the plan in the worktree and returns the report.
/// Steps run in order; the first failing (or timed-out) step stops the
/// loop (fail-fast). Every step runs under the scrubbed-env tier with
/// its own deadline and bounded, ANSI-stripped log (A2, INV-13).
///
/// # Errors
///
/// [`ReviewError::Cancelled`] when the cancel flag fires; [`anyhow::Error`]
/// for filesystem failures. A missing worktree is
/// [`ReviewError::MissingWorktree`], never a fabricated report.
pub fn run_review(
    worktree: &Path,
    plan: &[ReviewCommand],
    options: &ReviewOptions<'_>,
    on_event: &mut dyn FnMut(ReviewEvent),
) -> Result<ReviewReport> {
    let started = Instant::now();
    if !worktree.is_dir() {
        return Err(ReviewError::MissingWorktree.into());
    }
    if plan.is_empty() {
        on_event(ReviewEvent::Completed {
            status: ReviewStatus::NoCommands,
        });
        return Ok(ReviewReport {
            status: ReviewStatus::NoCommands,
            steps: Vec::new(),
            duration_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            first_failure: None,
        });
    }

    let mut steps = Vec::with_capacity(plan.len());
    let mut first_failure: Option<String> = None;
    let mut overall = ReviewStatus::Passed;
    for command in plan {
        if options.cancel.load(Ordering::Relaxed) {
            return Err(ReviewError::Cancelled.into());
        }
        on_event(ReviewEvent::StepStarted {
            label: command.label.clone(),
        });
        let step_started = Instant::now();
        let outcome = run_step(worktree, command, options, on_event)?;
        let duration_ms = step_started
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let status = outcome.status;
        let excerpt = (matches!(status, StepStatus::Failed | StepStatus::Timeout))
            .then(|| first_failure_excerpt(&outcome.log))
            .flatten();
        if first_failure.is_none()
            && let Some(excerpt) = excerpt.as_ref()
        {
            first_failure = Some(format!("{}: {}", command.label, excerpt));
        }
        on_event(ReviewEvent::StepFinished {
            label: command.label.clone(),
            status,
            duration_ms,
        });
        let failed = matches!(status, StepStatus::Failed | StepStatus::Timeout);
        steps.push(StepResult {
            label: command.label.clone(),
            program: command.program.clone(),
            status,
            exit_code: outcome.exit_code,
            duration_ms,
            log: outcome.log,
            sandbox: outcome.sandbox,
        });
        if failed {
            overall = ReviewStatus::Failed;
            break;
        }
    }
    on_event(ReviewEvent::Completed { status: overall });
    Ok(ReviewReport {
        status: overall,
        steps,
        duration_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
        first_failure,
    })
}

/// One step's raw outcome (the log is already stripped and capped).
struct StepOutcome {
    status: StepStatus,
    exit_code: Option<i32>,
    log: String,
    sandbox: Option<SandboxFacts>,
}

/// Runs one step under the scrubbed tier (A2) with the deadline and the
/// bounded log (INV-13). Output streams through `on_event` as it
/// arrives (T1), capped at `options.max_log_bytes`.
fn run_step(
    worktree: &Path,
    command: &ReviewCommand,
    options: &ReviewOptions<'_>,
    on_event: &mut dyn FnMut(ReviewEvent),
) -> Result<StepOutcome> {
    // M154: the policy prepares the tier once per step; a strict policy
    // without a denying tier fails closed here — the step records a
    // visible LaunchError, it never runs uncontained (T3, INV-15).
    let sandbox: Option<PreparedSandbox> = match &options.sandbox {
        Some(policy) => match sandbox::prepare(worktree, policy) {
            Ok(prepared) => Some(prepared),
            Err(err) => {
                return Ok(StepOutcome {
                    status: StepStatus::LaunchError,
                    exit_code: None,
                    log: format!("sandbox refused the step (fail closed): {err:#}"),
                    sandbox: None,
                });
            }
        },
        None => None,
    };
    let mut cmd = Command::new(&command.program);
    cmd.args(&command.args)
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match &sandbox {
        Some(prepared) => {
            // The tier's prefix (sandbox-exec / docker run …) wraps the
            // step; the env rides the tier's ops and the facts report.
            if !prepared.prefix.is_empty()
                && let [head, tail @ ..] = prepared.prefix.as_slice()
            {
                let program = head.clone();
                let mut prefix_args: Vec<String> = tail.to_vec();
                prefix_args.push(command.program.clone());
                cmd = Command::new(program);
                cmd.args(&prefix_args);
                cmd.args(&command.args);
            }
            crate::sandbox::apply_env_ops(&mut cmd, &prepared.env_ops, worktree);
            crate::sandbox::apply_rlimits_public();
        }
        None => scrub_env(&mut cmd),
    }
    let facts = sandbox.as_ref().map(|prepared| prepared.facts);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return Ok(StepOutcome {
                status: StepStatus::LaunchError,
                exit_code: None,
                log: format!("failed to launch {}: {err}", command.program),
                sandbox: facts,
            });
        }
    };

    // Two reader threads feed a shared buffer; the poll loop drains it
    // into the streamed events AND a local raw log. A step may leave
    // grandchildren alive after the kill (`sh -c 'sleep 30'` forks), so
    // the settle window below is bounded and unfinished readers detach
    // instead of blocking the report (no unsafe, INV-13).
    let cap = options.max_log_bytes;
    let buffer: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let done: Arc<[AtomicBool; 2]> = Arc::new([AtomicBool::new(false), AtomicBool::new(false)]);
    let stdout = child
        .stdout
        .take()
        .map(|stream| Box::new(stream) as Box<dyn Read + Send>);
    let stderr = child
        .stderr
        .take()
        .map(|stream| Box::new(stream) as Box<dyn Read + Send>);
    let mut reader_handles = Vec::new();
    for (slot, stream) in [stdout, stderr].into_iter().flatten().enumerate() {
        let sink = Arc::clone(&buffer);
        let flags = Arc::clone(&done);
        reader_handles.push((
            slot,
            std::thread::spawn(move || {
                let mut reader = stream;
                let mut chunk = [0_u8; 4_096];
                while let Ok(read) = reader.read(&mut chunk) {
                    if read == 0 {
                        break;
                    }
                    if let Ok(mut buf) = sink.lock() {
                        buf.extend_from_slice(&chunk[..read]);
                        if buf.len() > 4 * cap.max(1_024) {
                            buf.drain(..2 * cap.max(1_024));
                        }
                    }
                }
                flags[slot].store(true, Ordering::Relaxed);
            }),
        ));
    }

    let deadline = options.per_step_timeout;
    let started = Instant::now();
    let mut raw: Vec<u8> = Vec::new();
    let status;
    loop {
        // Drain the freshly arrived bytes into the event stream (T1:
        // the log streams as it arrives, ANSI already stripped) and the
        // local raw log the final cap reads.
        let new_bytes = match buffer.lock() {
            Ok(mut buf) => std::mem::take(&mut *buf),
            Err(_) => Vec::new(),
        };
        if !new_bytes.is_empty() {
            raw.extend_from_slice(&new_bytes);
            let text = strip_ansi(&String::from_utf8_lossy(&new_bytes));
            if !text.is_empty() {
                on_event(ReviewEvent::StepOutput {
                    label: command.label.clone(),
                    chunk: text,
                });
            }
        }
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = Some(exit);
                break;
            }
            Ok(None) => {
                if options.cancel.load(Ordering::Relaxed) {
                    // best-effort teardown: the child is being killed on timeout, an error here is not actionable (M29 T2)
                    let _ = child.kill();
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    return Err(ReviewError::Cancelled.into());
                }
                if started.elapsed() >= deadline {
                    // best-effort teardown: the child is being killed on timeout, an error here is not actionable (M29 T2)
                    let _ = child.kill();
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    status = None;
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                status = None;
                break;
            }
        }
    }
    // The settle window: give the readers 250 ms to see EOF, then drain
    // once more and detach any stragglers (grandchildren keep their pipe
    // open; the report never waits on them).
    let settle = Instant::now();
    while settle.elapsed() < Duration::from_millis(250) {
        if done.iter().all(|flag| flag.load(Ordering::Relaxed)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Ok(rest) = buffer.lock().map(|mut buf| std::mem::take(&mut *buf)) {
        raw.extend_from_slice(&rest);
    }
    for (_, handle) in reader_handles {
        // Dropping the JoinHandle detaches the thread: a straggler held
        // open by a surviving grandchild never blocks the report.
        drop(handle);
    }
    // The single bounded, ANSI-stripped log (INV-13).
    let text = strip_ansi(&String::from_utf8_lossy(&raw));
    let log = truncate_log_tail(&text, options.max_log_bytes);
    let exit_code = status.as_ref().and_then(std::process::ExitStatus::code);
    let step_status = if status.is_none() {
        StepStatus::Timeout
    } else if exit_code == Some(0) {
        StepStatus::Passed
    } else {
        StepStatus::Failed
    };
    Ok(StepOutcome {
        status: step_status,
        exit_code,
        log,
        sandbox: facts,
    })
}

/// Builds the bounded log tail (INV-13: the cap is honest, marked, and
/// keeps the failure summary that lives at the end of output).
#[must_use]
fn truncate_log_tail(log: &str, max_bytes: usize) -> String {
    if log.len() <= max_bytes {
        return log.to_string();
    }
    let mut cut = log.len() - max_bytes;
    while !log.is_char_boundary(cut) {
        cut -= 1;
    }
    // Snap forward to the next line start so the kept tail begins on a
    // clean line (advancing `cut` only shortens the kept tail, so the
    // cap still holds).
    if let Some(pos) = log[cut..].find('\n') {
        cut += pos + 1;
    }
    format!("(log truncated)\n{}", &log[cut..])
}

/// **A2** — the scrubbed-env tier: clears every inherited variable, then
/// restores only the allowlist plus the two constants (`TERM=dumb`,
/// `GIT_TERMINAL_PROMPT=0`). The exhaustive assertions live in the
/// module tests (`scrubbed_env_tier`).
fn scrub_env(cmd: &mut Command) {
    cmd.env_clear();
    for key in ENV_ALLOWLIST {
        if let Ok(value) = std::env::var(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("TERM", "dumb");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
}

/// Strips ANSI escape sequences (CSI `ESC [ … final`, OSC `ESC ] …
/// BEL/ST`) and bare `ESC` bytes (T1 "ANSI handling"): the stored log is
/// plain text the report and the store record render safely.
#[must_use]
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(current) = chars.next() {
        if current != '\u{1b}' {
            out.push(current);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                // CSI: consume through the final byte (@ through ~).
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_graphic() || next == ' ' {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: consume through BEL or ST (ESC \).
                chars.next();
                loop {
                    match chars.next() {
                        Some('\u{7}') | None => break,
                        Some('\u{1b}') => {
                            // consume the ESC introducer; the escape sequence continues below (M29 T2)
                            // consume the ESC introducer; the escape sequence continues below (M29 T2)
                            let _ = chars.next();
                            break;
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                // A bare escape byte (two-byte short forms): drop it and
                // the following byte when one exists.
                let _ = chars.next();
            }
        }
    }
    out
}

/// Extracts the first failure excerpt (A1): the first line carrying a
/// [`FAILURE_MARKERS`] match plus up to two context lines, each bounded,
/// so the cockpit renders the reason without the whole log.
#[must_use]
pub fn first_failure_excerpt(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if FAILURE_MARKERS.iter().any(|marker| {
            line.to_ascii_lowercase()
                .contains(&marker.to_ascii_lowercase())
        }) {
            let mut excerpt = Vec::new();
            for context in lines.iter().skip(index).take(3) {
                let bounded = match context.char_indices().nth(200) {
                    Some((idx, _)) => format!("{}…", &context[..idx]),
                    None => (*context).to_string(),
                };
                excerpt.push(bounded);
            }
            return Some(excerpt.join("\n"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// **A2** — the exhaustive env-set assertion the integration test
    /// references: the scrubbed tier sets exactly the allowlist (as
    /// present in the caller) plus the two pinned constants, and never
    /// any caller variable outside it.
    #[test]
    fn scrubbed_env_tier() {
        let mut cmd = Command::new("true");
        // A hostile/caller override must not survive the clear.
        cmd.env("BRAID_REVIEW_SECRET_PROBE", "leaked-secret-value");
        cmd.env("GIT_DIR", "/hostile");
        scrub_env(&mut cmd);
        let envs: BTreeSet<String> = cmd
            .get_envs()
            .filter(|(_, value)| value.is_some())
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        let mut expected = BTreeSet::new();
        for key in ENV_ALLOWLIST {
            if std::env::var_os(key).is_some() {
                expected.insert(key.to_string());
            }
        }
        expected.insert("TERM".to_string());
        expected.insert("GIT_TERMINAL_PROMPT".to_string());
        assert_eq!(envs, expected, "the tier sets exactly the allowlist");
    }

    /// The ANSI stripper handles the CSI, OSC and bare-escape shapes the
    /// common test runners emit.
    #[test]
    fn strip_ansi_covers_the_escape_shapes() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m"), "red");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}body"), "body");
        assert_eq!(strip_ansi("\u{1b}Abare"), "bare");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    /// The excerpt scanner picks the first marker line plus up to two
    /// context lines.
    #[test]
    fn excerpt_scanner() {
        let log = "ok\nwarning: minor\nerror: boom\n  at widget.rs:42\ntail\n";
        let excerpt = first_failure_excerpt(log).expect("the error line matches");
        assert!(excerpt.contains("error: boom"), "{excerpt:?}");
        assert!(excerpt.contains("widget.rs:42"), "{excerpt:?}");
        assert_eq!(first_failure_excerpt("all clean\n"), None);
    }
}
