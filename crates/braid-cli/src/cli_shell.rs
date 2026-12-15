//! The M184 shell-integration CLI arm (`docs/milestones/M184.md`): the
//! `braid integrate shell` executors (install/preview/uninstall over the
//! daemon-core [`ShellIntegrator`]) and the prompt-hook report entry the
//! installed hooks call (`braid report preexec|precmd`). T3: the report
//! entry is best-effort — every failure is a silent success so a prompt
//! is never blocked (the M55 T4 hook discipline).

use crate::cli_args::{IntegrateAction, ShellKindArg};
use anyhow::{Context, Result};
use braid_daemon::shell::{ShellError, ShellIntegrator};
use braid_model::shell::ShellKind;
use braid_proto::v2::ShellReportParams;
use std::path::{Path, PathBuf};

/// Maps the hook's lenient focused flag (the hook passes an unset env
/// var through verbatim) onto the honest boolean (T2).
#[must_use]
pub fn parse_focused(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Maps one hook invocation's argv onto the `shell.report` params (T1:
/// "report cwd/repo and command duration (not arguments by default)" —
/// the vocabulary carries no command arguments at all, INV-08). The
/// numeric fields parse leniently: a hook that passed something odd
/// reports `0` rather than failing the prompt (T3).
#[must_use]
pub fn parse_report_params(
    phase: &str,
    cwd: Option<&str>,
    branch: Option<&str>,
    duration: Option<&str>,
    exit: Option<&str>,
    focused: Option<&str>,
) -> ShellReportParams {
    ShellReportParams {
        phase: phase.to_string(),
        cwd: cwd.unwrap_or_default().to_string(),
        branch: branch.unwrap_or_default().to_string(),
        duration_ms: duration.and_then(|raw| parse_leading_u64(raw)).unwrap_or(0),
        exit_status: exit
            .and_then(|raw| raw.trim().parse::<i32>().ok())
            .unwrap_or(0),
        terminal_focused: focused.is_some_and(parse_focused),
    }
}

/// Parses the leading integer of `raw` (the zsh hook sends an arithmetic
/// expansion that may carry float noise).
fn parse_leading_u64(raw: &str) -> Option<u64> {
    let digits: String = raw
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<u64>().ok()
}

/// The prompt-hook report entry (T1/T3). Connects to the daemon socket,
/// reports once, and maps every failure onto a silent success so a
/// prompt is never blocked; on a live daemon the honest ack decides the
/// exit (still 0 — the hook's contract).
///
/// # Errors
///
/// Never in practice: every failure path collapses into `Ok(())` (the
/// hook discipline); the `Result` keeps the dispatch call shape.
pub fn run_shell_report(socket: Option<&Path>, params: ShellReportParams) -> Result<()> {
    let _ = report_inner(socket, &params); // T3: silent under any failure.
    Ok(())
}

fn report_inner(socket: Option<&Path>, params: &ShellReportParams) -> Result<(), ()> {
    let socket: std::borrow::Cow<Path> = match socket {
        Some(path) => std::borrow::Cow::Borrowed(path),
        None => match crate::query::configured_socket_path() {
            Ok(path) => std::borrow::Cow::Owned(path),
            Err(_) => return Err(()), // T3: the daemon is down — silent skip.
        },
    };
    let Ok(mut client) = crate::query::DaemonClient::connect(socket.as_ref()) else {
        return Err(()); // T3: the daemon is down — silent skip.
    };
    let _: braid_proto::v2::ShellReportResult = match client.request("shell.report", params) {
        Ok(result) => result,
        Err(_) => return Err(()), // A coded refusal is still a silent skip.
    };
    Ok(())
}

/// The `braid integrate shell` executors (T1: "installed via `braid
/// integrate shell` with backup/uninstall"). `rc` overrides the shell's
/// default rc path; the backup lives next to it (`<rc>.braid.bak`).
///
/// # Errors
///
/// surfaces the daemon-core [`ShellError`] (idempotent install refused,
/// uninstall without a marker, I/O) and the localized copy rides stdout.
pub fn run_shell_integrate(
    action: IntegrateAction,
    shell: ShellKindArg,
    rc: Option<&Path>,
) -> Result<()> {
    let kind = ShellKind::from(shell);
    let rc_path = match rc {
        Some(path) => path.to_path_buf(),
        None => home_rc(kind)?,
    };
    let backup_path = rc_path.with_extension("");
    let backup = rc_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(
            "{}.braid.bak",
            backup_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("rc")
        ));
    let integrator = ShellIntegrator::new();
    let plan = integrator.plan(kind, &rc_path.to_string_lossy(), &backup.to_string_lossy());
    match action {
        IntegrateAction::Preview => {
            println!(
                "{}",
                rust_i18n::t!("cli.integrate.shell.preview", path = rc_path.display())
            );
            print!("{}", plan.marker_block);
            Ok(())
        }
        IntegrateAction::Install => match integrator.install(&plan) {
            Ok(()) => {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.shell.installed",
                        path = rc_path.display(),
                        backup = backup.display()
                    )
                );
                Ok(())
            }
            Err(ShellError::AlreadyInstalled) => Err(anyhow::anyhow!(
                "{}",
                rust_i18n::t!("cli.integrate.already", path = rc_path.display())
            )),
            Err(err) => Err(anyhow::anyhow!("{err}")),
        },
        IntegrateAction::Uninstall => match integrator.uninstall(&plan) {
            Ok(()) => {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.shell.uninstalled",
                        path = rc_path.display(),
                        restored = backup.display()
                    )
                );
                Ok(())
            }
            Err(err) => Err(anyhow::anyhow!("{err}").context(err.to_string())),
        },
    }
}

/// The shell's default rc under `$HOME` (T1's default install target).
fn home_rc(kind: ShellKind) -> Result<PathBuf> {
    let home = dirs::home_dir().context("resolving $HOME for the shell rc")?;
    Ok(home.join(kind.default_rc()))
}
