//! The M16 T1 check catalogue: every failure class of the milestone maps to
//! one check that answers `{id, status, evidence, remedy_id}` (T2). All
//! reads go through [`DoctorContext`] — no direct process-environment reads
//! — so the suite is deterministic under test.

use super::{CheckResult, CheckStatus, DoctorContext, remedy_for};
use braid_platform::{nm, unix};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Free-space threshold for the disk check: 1 GiB.
const DISK_WARN_BYTES: u64 = 1024 * 1024 * 1024;
/// Clock-skew tolerance: file mtimes more than 5 minutes in the future.
const SKEW_TOLERANCE_MS: i64 = 5 * 60 * 1000;

/// Runs every check in catalogue order.
#[must_use]
pub fn run_all(context: &DoctorContext) -> Vec<CheckResult> {
    vec![
        daemon_alive(context),
        run_permissions(context),
        logs_permissions(context),
        launch_agent(context),
        binary_signature(context),
        host_manifests(context),
        tcc_accessibility(context),
        tcc_screen_capture(),
        repos_root(context),
        tool(context, "tools.git", "git"),
        tool(context, "tools.gh", "gh"),
        disk_space(context),
        clock_skew(context),
        crate::crash::doctor_check(context),
    ]
}

fn result(id: &str, status: CheckStatus, evidence: impl Into<String>) -> CheckResult {
    CheckResult {
        id: id.to_string(),
        status,
        evidence: evidence.into(),
        remedy_id: (status != CheckStatus::Pass)
            .then(|| remedy_for(id).map(str::to_owned))
            .flatten(),
    }
}

/// Whether the daemon socket accepts a connection right now.
fn daemon_alive(context: &DoctorContext) -> CheckResult {
    let socket = PathBuf::from(&context.config.daemon.socket_path);
    match std::os::unix::net::UnixStream::connect(&socket) {
        Ok(stream) => {
            // The connection is dropped immediately: liveness evidence only —
            // the pid-level audit already lives in the daemon (M9 T2).
            drop(stream);
            result(
                "daemon.alive",
                CheckStatus::Pass,
                format!("socket {} accepting connections", socket.display()),
            )
        }
        Err(error) => result(
            "daemon.alive",
            CheckStatus::Fail,
            format!("cannot connect to {}: {error}", socket.display()),
        ),
    }
}

/// The private run directory (socket parent) must be 0700 (INV-10).
fn run_permissions(context: &DoctorContext) -> CheckResult {
    let socket = PathBuf::from(&context.config.daemon.socket_path);
    let Some(run_dir) = socket.parent().map(Path::to_path_buf) else {
        return result(
            "run.permissions",
            CheckStatus::Warn,
            "socket path has no parent directory",
        );
    };
    if !run_dir.is_dir() {
        return result(
            "run.permissions",
            CheckStatus::Warn,
            format!("run directory {} does not exist yet", run_dir.display()),
        );
    }
    let mode = fs::metadata(&run_dir).map_or(0, |meta| meta.permissions().mode());
    let bits = mode & 0o777;
    if bits == 0o700 {
        result(
            "run.permissions",
            CheckStatus::Pass,
            format!("{} is 0700", run_dir.display()),
        )
    } else {
        result(
            "run.permissions",
            CheckStatus::Warn,
            format!("{} is {:o}, expected 0700", run_dir.display(), bits),
        )
    }
}

/// The M15 log directory and its files stay private (0700 dir, 0600 files).
fn logs_permissions(context: &DoctorContext) -> CheckResult {
    if !context.log_dir.is_dir() {
        return result(
            "logs.permissions",
            CheckStatus::Pass,
            "log directory does not exist yet (nothing to expose)",
        );
    }
    let mode = fs::metadata(&context.log_dir).map_or(0, |meta| meta.permissions().mode());
    let bits = mode & 0o777;
    if bits != 0o700 {
        return result(
            "logs.permissions",
            CheckStatus::Warn,
            format!("{} is {:o}, expected 0700", context.log_dir.display(), bits),
        );
    }
    let mut loose = 0_usize;
    if let Ok(entries) = fs::read_dir(&context.log_dir) {
        for entry in entries.filter_map(Result::ok) {
            if entry.path().is_file()
                && entry.metadata().map_or(0, |meta| meta.permissions().mode()) & 0o777 != 0o600
            {
                loose += 1;
            }
        }
    }
    if loose == 0 {
        result(
            "logs.permissions",
            CheckStatus::Pass,
            "directory 0700, all files 0600",
        )
    } else {
        result(
            "logs.permissions",
            CheckStatus::Warn,
            format!("{loose} log files are wider than 0600"),
        )
    }
}

/// The launchd agent: honestly `Skipped` where launchd cannot exist, `Warn`
/// where the `LaunchAgents` directory exists but the agent is not installed.
fn launch_agent(context: &DoctorContext) -> CheckResult {
    let launch_agents = context.home_dir.join("Library/LaunchAgents");
    if !launch_agents.is_dir() {
        return result(
            "launch.agent",
            CheckStatus::Skipped,
            "no LaunchAgents directory on this machine (not a launchd installation)",
        );
    }
    let plist = launch_agents.join("com.contextbraid.daemon.plist");
    match fs::read_to_string(&plist) {
        Ok(body) if body.contains("com.contextbraid.daemon") => result(
            "launch.agent",
            CheckStatus::Pass,
            format!("{} registered", plist.display()),
        ),
        Ok(_) => result(
            "launch.agent",
            CheckStatus::Warn,
            format!(
                "{} exists but does not reference com.contextbraid.daemon",
                plist.display()
            ),
        ),
        Err(_) => result(
            "launch.agent",
            CheckStatus::Warn,
            format!("{} missing", plist.display()),
        ),
    }
}

/// Code signature: `codesign --verify` when the tool exists on the platform;
/// honest `Skipped` everywhere else (no invented verdicts).
fn binary_signature(context: &DoctorContext) -> CheckResult {
    let Some(codesign) = find_program("codesign", &context.search_path) else {
        return result(
            "binary.signature",
            CheckStatus::Skipped,
            "codesign not available on this platform",
        );
    };
    let current = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("braid"));
    let verification = std::process::Command::new(&codesign)
        .arg("--verify")
        .arg("--quiet")
        .arg(&current)
        .output();
    match verification {
        Ok(output) if output.status.success() => result(
            "binary.signature",
            CheckStatus::Pass,
            format!("{} verified", current.display()),
        ),
        Ok(output) => result(
            "binary.signature",
            CheckStatus::Fail,
            format!(
                "{} failed verification: {}",
                current.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ),
        Err(error) => result(
            "binary.signature",
            CheckStatus::Skipped,
            format!("codesign could not run: {error}"),
        ),
    }
}

/// Browser native-messaging manifests (M47 T3, `docs/milestones/M47.md`):
/// the check is registry-driven and scoped to the browsers the installation
/// probe detects — for every installed browser the manifest must exist,
/// parse, and point at the current host link. A manifest pointing at a
/// deleted binary is a `Fail`; a missing or malformed one is a `Warn`
/// (both are repaired by `--fix`, M47 A2). No detected browser answers an
/// honest `Skipped` (INV-15) instead of a guessed verdict.
fn host_manifests(context: &DoctorContext) -> CheckResult {
    let app_support = nm::app_support_root(&context.home_dir);
    let targets = nm::detected_targets(context.handles.apps.as_ref());
    if targets.is_empty() {
        return result(
            "host.manifests",
            CheckStatus::Skipped,
            "no supported browser detected on this machine (nothing to verify)",
        );
    }
    let expected_host = nm::host_link(&app_support);
    let audits = nm::audit_manifests(&app_support, &expected_host, &targets);
    let total = audits.len();
    let mut names = Vec::new();
    for audit in &audits {
        names.push(audit.target);
    }
    let stale: Vec<String> = audits
        .iter()
        .filter_map(|audit| {
            audit.problem.as_ref().map(|problem| match problem {
                nm::ManifestProblem::StaleBinary { found } => {
                    format!("{} → stale binary {}", audit.target, found)
                }
                _ => format!("{} → {}", audit.target, audit.manifest.display()),
            })
        })
        .collect();
    let missing = audits
        .iter()
        .filter(|audit| {
            matches!(
                audit.problem,
                Some(nm::ManifestProblem::Missing | nm::ManifestProblem::Malformed)
            )
        })
        .count();
    let broken = audits
        .iter()
        .filter(|audit| audit.problem.is_some())
        .count();
    if audits
        .iter()
        .any(|audit| matches!(audit.problem, Some(nm::ManifestProblem::StaleBinary { .. })))
    {
        result(
            "host.manifests",
            CheckStatus::Fail,
            format!(
                "{broken}/{total} installed browser manifest(s) broken ({names:?}): {}",
                stale.join("; ")
            ),
        )
    } else if broken > 0 {
        result(
            "host.manifests",
            CheckStatus::Warn,
            format!(
                "{missing}/{total} installed browser manifest(s) missing or malformed ({names:?})"
            ),
        )
    } else {
        result(
            "host.manifests",
            CheckStatus::Pass,
            format!("{total}/{total} installed browser manifest(s) verified ({names:?})"),
        )
    }
}

/// Accessibility permission through the platform probe (real on macOS,
/// scriptable on the fake).
fn tcc_accessibility(context: &DoctorContext) -> CheckResult {
    if context.handles.ax.accessibility_granted() {
        result(
            "tcc.accessibility",
            CheckStatus::Pass,
            "Accessibility granted",
        )
    } else {
        result(
            "tcc.accessibility",
            CheckStatus::Fail,
            "Accessibility not granted",
        )
    }
}

/// Screen Recording preflight has no platform probe yet — the honest answer
/// is `Skipped` with the remedy, not a guess (INV-15). The `CGPreflight`
/// probe lands with the macOS-runtime pass of M16 (see PR notes).
fn tcc_screen_capture() -> CheckResult {
    result(
        "tcc.screen_capture",
        CheckStatus::Skipped,
        "Screen Recording preflight is not exposed by the platform layer yet",
    )
}

/// The configured repos root exists and holds at least one repository.
fn repos_root(context: &DoctorContext) -> CheckResult {
    let root = super::expand_home(&context.config.repos.root_dir, &context.home_dir);
    if !root.is_dir() {
        return result(
            "repos.root",
            CheckStatus::Fail,
            format!("repositories root {} does not exist", root.display()),
        );
    }
    let repos = fs::read_dir(&root).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().join(".git").exists())
            .count()
    });
    if repos == 0 {
        result(
            "repos.root",
            CheckStatus::Warn,
            format!("{} exists but contains no git repositories", root.display()),
        )
    } else {
        result(
            "repos.root",
            CheckStatus::Pass,
            format!("{} holds {repos} repositories", root.display()),
        )
    }
}

/// One external tool on the search path.
fn tool(context: &DoctorContext, id: &str, name: &str) -> CheckResult {
    match find_program(name, &context.search_path) {
        Some(path) => result(
            id,
            CheckStatus::Pass,
            format!("{name} at {}", path.display()),
        ),
        None => result(id, CheckStatus::Warn, format!("{name} not found on PATH")),
    }
}

/// Free bytes on the filesystem holding the run directory.
fn disk_space(context: &DoctorContext) -> CheckResult {
    let socket = PathBuf::from(&context.config.daemon.socket_path);
    let probe_dir = socket
        .parent()
        .map_or(context.log_dir.clone(), Path::to_path_buf);
    let Some(free) = unix::available_bytes(&probe_dir) else {
        return result(
            "disk.space",
            CheckStatus::Skipped,
            format!(
                "filesystem for {} could not be queried",
                probe_dir.display()
            ),
        );
    };
    if free < DISK_WARN_BYTES {
        result(
            "disk.space",
            CheckStatus::Warn,
            format!(
                "{} free on {} — under the 1 GiB comfort margin",
                free,
                probe_dir.display()
            ),
        )
    } else {
        result(
            "disk.space",
            CheckStatus::Pass,
            format!("{free} bytes free on {}", probe_dir.display()),
        )
    }
}

/// Local clock-skew heuristic: log files stamped in the future (no network
/// probe — INV-08: zero egress).
fn clock_skew(context: &DoctorContext) -> CheckResult {
    let mut future = 0_usize;
    if let Ok(entries) = fs::read_dir(&context.log_dir) {
        for entry in entries.filter_map(Result::ok) {
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let mtime_ms = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            if mtime_ms > context.now_ms + SKEW_TOLERANCE_MS {
                future += 1;
            }
        }
    }
    if future == 0 {
        result(
            "clock.skew",
            CheckStatus::Pass,
            "no log file is stamped in the future",
        )
    } else {
        result(
            "clock.skew",
            CheckStatus::Warn,
            format!("{future} log file(s) carry future timestamps — the system clock may be wrong"),
        )
    }
}

/// Finds an executable on a `PATH`-style search string (injected for tests).
#[must_use]
pub fn find_program(name: &str, search_path: &str) -> Option<PathBuf> {
    for dir in search_path.split(':').filter(|d| !d.is_empty()) {
        let candidate = Path::new(dir).join(name);
        if candidate.is_file()
            && candidate
                .metadata()
                .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
        {
            return Some(candidate);
        }
    }
    None
}
