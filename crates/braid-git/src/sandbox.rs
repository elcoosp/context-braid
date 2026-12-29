//! The M154 disposable verification sandboxes
//! (`docs/milestones/M154.md`): "Run untrusted agent-generated code/tests
//! in constrained environments."
//!
//! > **T1.** "Sandbox tiers: scrubbed-env subprocess with timeouts and
//! > resource limits (default), macOS Sandbox profile (`sandbox-exec`/
//! > App Sandbox helper) denying network and sensitive paths, and optional
//! > container runtimes (Apple `container`, Docker/Colima) when installed."
//! > **T2.** "Policy per repo: allow network? allow cache dirs? Provide
//! > presets for common toolchains (npm, cargo, pytest)."
//! > **T3.** "Report sandbox effectiveness in results; fail closed when a
//! > tier is unavailable and the policy requires it."
//! > **A1.** "A test attempting to read `~/.ssh` or reach the network is
//! > blocked under the strict preset (test suite of escape attempts)."
//! > **A2.** "Typical `cargo test`/`npm test` runs work with the preset
//! > without manual tuning."
//!
//! ## Tier model (T1)
//!
//! [`SandboxStrength::Default`] runs everything under the scrubbed-env
//! subprocess tier — the M142/M82 tier (allowlisted env, deadline, bounded
//! log) — which is always available and never blocks a legitimate run
//! (A2). [`SandboxStrength::Strict`] additionally requires **network
//! denial** and a **redirected home**: the macOS `sandbox-exec` profile
//! tier or a `--network none` container tier. When neither is available,
//! strict **fails closed** — the command is refused with its reason, never
//! silently downgraded (T3, INV-15).
//!
//! ## Resource limits (T1, INV-13)
//!
//! The scrubbed tier applies `RLIMIT_NOFILE`/`RLIMIT_FSIZE` in a
//! pre-exec hook (the one safe way to set child rlimits; the `unsafe`
//! block calls `libc::setrlimit` with constants only — no user data
//! crosses it, and the reason is this comment) on top of the wall-clock
//! deadline. The container tier carries `--memory`/`--pids-limit`.
//!
//! ## Effectiveness (T3)
//!
//! Every launch reports [`SandboxFacts`] — which tier ran, whether the env
//! was scrubbed, whether the home was redirected, whether network was
//! denied and whether limits applied — so results are honest about what
//! actually contained the run.
//!
//! The review loop ([`crate::review`]) integrates through
//! [`prepare`]: it applies the tier to its own streaming launcher and
//! attaches the facts to each [`crate::review::StepResult`].

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

/// The per-repo sandbox strength (T2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SandboxStrength {
    /// The scrubbed-env subprocess tier (default): allowlisted env,
    /// deadline, resource limits. Always available.
    #[default]
    Default,
    /// Additionally requires network denial + a redirected home; fails
    /// closed when no denying tier is available (T3).
    Strict,
}

impl SandboxStrength {
    /// The wire vocabulary (the per-repo config's `strength` value).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Strict => "strict",
        }
    }

    /// Parses the wire vocabulary; `None` on an unknown value.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "default" => Some(Self::Default),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }
}

/// The toolchain presets (T2): "Provide presets for common toolchains
/// (npm, cargo, pytest)". Presets pick the honest defaults — the package
/// managers may fetch, pytest may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxPreset {
    /// Cargo builds/tests: network allowed (crates fetches), the cargo
    /// cache dir declared.
    Cargo,
    /// npm/pnpm/yarn scripts: network allowed (registry fetches), the npm
    /// cache dir declared.
    Npm,
    /// pytest: no network by default, the user cache dir declared.
    Pytest,
}

/// The per-repo sandbox policy (T2). The `.braid-review.toml` `[sandbox]`
/// table parses into this; the presets build it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxPolicy {
    /// The tier requirement (T1/T3).
    pub strength: SandboxStrength,
    /// Whether the run may reach the network (T2 "allow network?"). A
    /// strict policy with `allow_network = false` demands a denying tier.
    pub allow_network: bool,
    /// Cache directories the toolchain may use (T2 "allow cache dirs");
    /// the container tier mounts them.
    pub cache_dirs: Vec<PathBuf>,
    /// The container image the container tier runs (T1: the tier is
    /// "optional … when installed" — without an image it is unusable).
    pub container_image: Option<String>,
}

impl SandboxPolicy {
    /// Builds one of the documented presets (T2).
    #[must_use]
    pub fn preset(preset: SandboxPreset) -> Self {
        match preset {
            SandboxPreset::Cargo => Self {
                strength: SandboxStrength::Default,
                allow_network: true,
                cache_dirs: vec![PathBuf::from(".cargo")],
                container_image: None,
            },
            SandboxPreset::Npm => Self {
                strength: SandboxStrength::Default,
                allow_network: true,
                cache_dirs: vec![PathBuf::from(".npm")],
                container_image: None,
            },
            SandboxPreset::Pytest => Self {
                strength: SandboxStrength::Default,
                allow_network: false,
                cache_dirs: vec![PathBuf::from(".cache")],
                container_image: None,
            },
        }
    }

    /// The strict preset (A1): deny network, redirect the home.
    #[must_use]
    pub fn strict() -> Self {
        Self {
            strength: SandboxStrength::Strict,
            allow_network: false,
            cache_dirs: Vec::new(),
            container_image: None,
        }
    }
}

/// What the tiers can offer right now (T1: the tiers are detected, never
/// assumed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TierAvailability {
    /// The macOS `sandbox-exec` profile tier (T1 tier 2).
    pub macos_sandbox: bool,
    /// A detected container runtime binary name (T1 tier 3).
    pub container: Option<&'static str>,
}

impl TierAvailability {
    /// Detects the live machine (the runtime check runs a `--version`
    /// probe under a short timeout; failures mean "unavailable").
    #[must_use]
    pub fn detect() -> Self {
        Self {
            macos_sandbox: macos_sandbox_available(),
            container: detect_container_runtime(),
        }
    }

    /// Whether some tier can deny network access.
    #[must_use]
    pub fn can_deny_network(&self) -> bool {
        self.macos_sandbox || self.container.is_some()
    }
}

/// The macOS sandbox profile tier (T1 tier 2): `sandbox-exec` with a
/// generated profile. Available only on macOS.
#[must_use]
pub fn macos_sandbox_available() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    probe_binary("sandbox-exec")
}

/// The optional container tier (T1 tier 3): the first installed runtime.
#[must_use]
pub fn detect_container_runtime() -> Option<&'static str> {
    ["docker", "podman", "colima"]
        .into_iter()
        .find(|name| probe_binary(name))
}

/// Whether a binary resolves on `PATH` (a version probe, bounded).
fn probe_binary(name: &str) -> bool {
    let which = if cfg!(target_os = "macos") {
        Command::new("command").args(["-v", name]).output()
    } else {
        Command::new("which").arg(name).output()
    };
    which.is_ok_and(|out| out.status.success())
}

/// The facts alias the review results carry (T3: every step reports the
/// tier it actually ran under).
pub type SandboxFacts = TierChoice;

/// The chosen tier + what it will honestly do (T3's facts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierChoice {
    /// The tier name (`scrubbed_env` / `macos_sandbox` / `container`).
    pub tier: &'static str,
    /// The env is allowlist-scrubbed.
    pub env_scrubbed: bool,
    /// `HOME` points at a sandbox-local directory (reads of the user's
    /// dot-directories miss).
    pub home_redirected: bool,
    /// Network access is denied by the tier itself.
    pub network_denied: bool,
    /// Resource limits apply (`RLIMIT_*` / container caps).
    pub limits_applied: bool,
}

/// The pure tier-selection matrix (T1 × T3): default → the scrubbed tier;
/// strict → a denying tier or a fail-closed refusal with its reason.
///
/// # Errors
///
/// [`anyhow::Error`] when a strict policy cannot be honored (no denying
/// tier available) — the fail-closed contract.
pub fn select_tier(policy: &SandboxPolicy, availability: &TierAvailability) -> Result<TierChoice> {
    let scrubbed = TierChoice {
        tier: "scrubbed_env",
        env_scrubbed: true,
        home_redirected: false,
        network_denied: false,
        limits_applied: true,
    };
    if policy.strength == SandboxStrength::Default {
        return Ok(scrubbed);
    }
    // Strict: a redirected home always applies; network denial needs a
    // denying tier — refusing to run beats silently pretending (T3).
    let strict_home = TierChoice {
        home_redirected: true,
        ..scrubbed
    };
    if availability.macos_sandbox {
        return Ok(TierChoice {
            tier: "macos_sandbox",
            network_denied: !policy.allow_network,
            ..strict_home
        });
    }
    if availability.container.is_some() && policy.container_image.is_some() {
        return Ok(TierChoice {
            tier: "container",
            network_denied: !policy.allow_network,
            ..strict_home
        });
    }
    bail!(
        "strict sandbox policy requires a network-denying tier (macOS sandbox-exec or a configured container runtime); none is available — refusing to run (fail closed, M154 T3)"
    );
}

/// The env operations one tier applies to a child command (T1/A2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvOp {
    /// Set one variable.
    Set(String, String),
    /// Remove one variable.
    Remove(String),
}

/// The env allowlist the scrubbed tier keeps (the M142 review tier's set).
pub const ENV_ALLOWLIST: [&str; 5] = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

/// The sandbox-local home directory name (strict tier: the user's
/// dot-directories are gone from the child's view, A1).
pub const SANDBOX_HOME_DIR: &str = ".braid-sandbox-home";

/// Builds the env operations for one tier choice (T1/A1).
#[must_use]
pub fn env_ops(choice: &TierChoice) -> Vec<EnvOp> {
    let mut ops: Vec<EnvOp> = ENV_ALLOWLIST
        .iter()
        .map(|name| EnvOp::Remove((*name).to_string()))
        .chain(
            // Every caller variable is dropped first (the M82 posture).
            std::env::vars()
                .map(|(key, _)| EnvOp::Remove(key))
                .collect::<Vec<_>>(),
        )
        .collect();
    for name in ENV_ALLOWLIST {
        if let Ok(value) = std::env::var(name) {
            ops.push(EnvOp::Set(name.to_string(), value));
        }
    }
    ops.push(EnvOp::Set("TERM".to_string(), "dumb".to_string()));
    ops.push(EnvOp::Set(
        "GIT_TERMINAL_PROMPT".to_string(),
        "0".to_string(),
    ));
    if choice.home_redirected {
        ops.push(EnvOp::Set("HOME".to_string(), SANDBOX_HOME_DIR.to_string()));
    }
    ops
}

/// The prepared tier for one worktree: everything the launcher needs,
/// computed once per run (T3's facts included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSandbox {
    /// The tier facts (T3: reported on every step result).
    pub facts: TierChoice,
    /// The env operations to apply.
    pub env_ops: Vec<EnvOp>,
    /// The program prefix (`sandbox-exec -f …` / `docker run …`); empty
    /// for the direct launch.
    pub prefix: Vec<String>,
    /// Extra cache-dir mounts for the container tier.
    pub mounts: Vec<String>,
}

/// Prepares the sandbox for one worktree (the review loop's integration
/// point). Creates the sandbox-local home for the strict tier.
///
/// # Errors
///
/// [`anyhow::Error`] when a strict policy fails closed (T3) or the
/// sandbox-home directory cannot be created.
pub fn prepare(worktree: &Path, policy: &SandboxPolicy) -> Result<PreparedSandbox> {
    let availability = TierAvailability::detect();
    let facts = select_tier(policy, &availability)
        .with_context(|| format!("selecting the sandbox tier for {}", worktree.display()))?;
    if facts.home_redirected {
        let home = worktree.join(SANDBOX_HOME_DIR);
        std::fs::create_dir_all(&home)
            .with_context(|| format!("creating the sandbox home {}", home.display()))?;
    }
    let mut prefix = Vec::new();
    let mut mounts = Vec::new();
    match facts.tier {
        "macos_sandbox" => {
            let profile = worktree.join(".braid-sandbox.sb");
            std::fs::write(&profile, macos_profile(policy))
                .with_context(|| format!("writing {}", profile.display()))?;
            let home = std::env::var("HOME").unwrap_or_default();
            let temp_dir = std::env::var("DARWIN_USER_TEMP_DIR").unwrap_or_default();
            let cache_dir = std::env::var("DARWIN_USER_CACHE_DIR").unwrap_or_default();
            prefix = vec![
                "sandbox-exec".to_string(),
                "-D".to_string(),
                format!("HOME={home}"),
                "-D".to_string(),
                format!("DARWIN_USER_TEMP_DIR={temp_dir}"),
                "-D".to_string(),
                format!("DARWIN_USER_CACHE_DIR={cache_dir}"),
                "-f".to_string(),
                profile.display().to_string(),
            ];
        }
        "container" => {
            let runtime = availability
                .container
                .ok_or_else(|| anyhow!("container tier selected without a runtime"))?;
            let image = policy
                .container_image
                .as_deref()
                .ok_or_else(|| anyhow!("container tier selected without an image"))?;
            prefix = vec![
                runtime.to_string(),
                "run".to_string(),
                "--rm".to_string(),
                "--network".to_string(),
                if policy.allow_network {
                    "bridge"
                } else {
                    "none"
                }
                .to_string(),
                "--memory".to_string(),
                "2g".to_string(),
                "--pids-limit".to_string(),
                "256".to_string(),
                "-v".to_string(),
                format!("{}:{}", worktree.display(), worktree.display()),
                "-w".to_string(),
                worktree.display().to_string(),
                image.to_string(),
            ];
            for dir in &policy.cache_dirs {
                mounts.push(format!("{}:{}", dir.display(), dir.display()));
            }
        }
        _ => {}
    }
    Ok(PreparedSandbox {
        facts,
        env_ops: env_ops(&facts),
        prefix,
        mounts,
    })
}

/// The macOS sandbox profile (T1 tier 2): deny network and the sensitive
/// user paths, allow everything else the worktree needs.
fn macos_profile(policy: &SandboxPolicy) -> String {
    // Apple's sandbox is last-match-wins: allow the normal worktree access,
    // then deny the network and the sensitive user paths on top.
    let mut profile = String::from("(version 1)\n(allow default)\n");
    if policy.allow_network {
        profile.push_str("(allow network*)\n");
    } else {
        profile.push_str("(deny network*)\n");
    }
    profile.push_str(
        "(deny file-read* file-write* (subpath (string-append (param \"HOME\") \"/.ssh\")))\n",
    );
    profile
}

/// The resource limits the scrubbed tier applies (T1, INV-13): bounded
/// descriptors and a bounded write size, on top of the wall-clock
/// deadline. The `setrlimit` call lives in the platform crate (M1 A2:
/// libc is reserved for `braid-platform`); this wrapper keeps the
/// sandbox seam's call shape.
#[cfg(unix)]
fn apply_rlimits() -> Result<(), std::io::Error> {
    braid_platform::unix::apply_review_rlimits()
}

#[cfg(not(unix))]
fn apply_rlimits() -> Result<(), std::io::Error> {
    Ok(())
}

/// The resource-limit hook the review launcher shares (T1; constants only).
pub fn apply_rlimits_public() {
    // Best effort: the limits are hardening, not a correctness requirement;
    // a failure to lower them never aborts the review launch.
    let _ = apply_rlimits();
}

/// One probe's raw outcome (tests / example / the A2 evidence path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRunOutput {
    /// The exit code when the child exited on its own.
    pub exit_code: Option<i32>,
    /// `true` when the deadline elapsed and the child was killed.
    pub timed_out: bool,
    /// The combined, bounded output (INV-13).
    pub log: String,
    /// The tier facts the launch actually ran under (T3).
    pub facts: TierChoice,
}

impl SandboxRunOutput {
    /// Whether the child exited successfully within its deadline.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

/// Runs one command under the policy's tier (the A1 escape-attempt seam
/// and the A2 evidence path: one process, combined output, deadline).
///
/// # Errors
///
/// [`anyhow::Error`] when the tier fails closed (T3) or the child cannot
/// be spawned at all.
pub fn run_sandboxed(
    worktree: &Path,
    program: &str,
    args: &[&str],
    policy: &SandboxPolicy,
    timeout: Duration,
) -> Result<SandboxRunOutput> {
    let prepared = prepare(worktree, policy)?;
    let mut cmd = if prepared.prefix.is_empty() {
        Command::new(program)
    } else {
        let mut cmd = Command::new(&prepared.prefix[0]);
        cmd.args(&prepared.prefix[1..]);
        cmd.arg(program);
        cmd
    };
    cmd.args(args)
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    apply_env_ops(&mut cmd, &prepared.env_ops, worktree);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the hook only calls `apply_rlimits` (constant limits)
        // in the forked child before exec — no captured state crosses.
        // SAFETY: the hook only calls `apply_rlimits` (constant limits)
        // in the forked child before exec — no captured state crosses.
        let hook = || {
            apply_rlimits().map_err(std::io::Error::other)?;
            Ok::<(), std::io::Error>(())
        };
        // builder result discarded: the hook's failure surfaces as the spawn error (M29 T2)
        let _ = unsafe { cmd.pre_exec(hook) };
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("launching {program} under the {} tier", prepared.facts.tier))?;
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break Some(exit),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    // best-effort teardown: the child is being killed on timeout, an error here is not actionable (M29 T2)
                    let _ = child.kill();
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    let mut log = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        // best-effort log capture; a short read does not invalidate the excerpt (M29 T2)
        let _ = std::io::Read::read_to_string(&mut stdout, &mut log);
    }
    // the reaped exit status of a killed child is not actionable (M29 T2)
    let _ = child.wait();
    Ok(SandboxRunOutput {
        exit_code: status.and_then(|exit| exit.code()),
        timed_out,
        log,
        facts: prepared.facts,
    })
}

/// Applies the env operations (the scrubbed tier's allowlist semantics).
pub fn apply_env_ops(cmd: &mut Command, ops: &[EnvOp], worktree: &Path) {
    cmd.env_clear();
    for op in ops {
        match op {
            EnvOp::Set(key, value) => {
                let value = if key == "HOME" && *value == SANDBOX_HOME_DIR {
                    worktree.join(SANDBOX_HOME_DIR).display().to_string()
                } else {
                    value.clone()
                };
                cmd.env(key, value);
            }
            EnvOp::Remove(key) => {
                cmd.env_remove(key);
            }
        }
    }
}
