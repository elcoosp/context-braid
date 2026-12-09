//! Mechanical M1 A3 split from `safe_ops.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `safe_ops.rs` re-exports these items.

use crate::safe_ops::{
    Confirmation, ForceRequest, PreflightReport, SafeOp, SafeOpError, SafeOpEvent, SafeOpOutcome,
    UndoSpec, preflight_report,
};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The hard deadline one `git` subprocess may take (T1: "timeouts").
const OP_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs one cockpit operation (T1/T2/A1): pre-flight → typed refusals →
/// confirmed subprocess → outcome with its undo spec.
///
/// # Errors
///
/// [`SafeOpError`] per the taxonomy; the cancel flag aborts between
/// phases with [`SafeOpError::Cancelled`].
pub fn run_op(
    repo_path: &Path,
    op: &SafeOp,
    confirmation: Confirmation,
    force: ForceRequest,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(SafeOpEvent),
) -> Result<SafeOpOutcome, SafeOpError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(SafeOpError::Cancelled);
    }
    on_event(SafeOpEvent::Started { op: op.label() });

    // T2: the divergence pre-flight must see the upstream as it is now —
    // the local remote-tracking ref is only as fresh as the last fetch,
    // so the divergence-sensitive ops fetch first (best-effort: an
    // unreachable remote surfaces at the op's own subprocess step).
    if matches!(op, SafeOp::PullFastForward | SafeOp::Push) {
        // Best-effort fetch refresh: the op's own steps re-check upstream,
        // so a failed pre-fetch only degrades ahead/behind (M29 T2 rationale).
        let _ = run_git(repo_path, &["fetch", "--quiet", "--all"], OP_TIMEOUT);
    }

    let report = preflight_report(repo_path).map_err(|err| SafeOpError::Git(err.to_string()))?;
    on_event(SafeOpEvent::Preflight {
        report: report.clone(),
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(SafeOpError::Cancelled);
    }

    match op {
        SafeOp::Fetch => {
            let output = run_git(repo_path, &["fetch", "--quiet", "origin"], OP_TIMEOUT)?;
            let head_after = head_sha(repo_path)?;
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::Fetch {
                remote: "origin".to_string(),
                head_after,
            })
        }
        SafeOp::PullFastForward => {
            // T2 pre-flight: a diverged branch would need a merge — refuse.
            if report.ahead > 0 && report.behind > 0 {
                refused(
                    on_event,
                    SafeOpError::Diverged {
                        ahead: report.ahead,
                        behind: report.behind,
                    },
                )?;
            }
            // The dirty tree makes a pull a merge risk — refuse.
            if report.has_tracked_changes() {
                refused(
                    on_event,
                    SafeOpError::Git("pull refuses a dirty tree — stash or commit first".into()),
                )?;
            }
            let old_head = head_sha(repo_path)?;
            let output = run_git(repo_path, &["pull", "--ff-only", "--quiet"], OP_TIMEOUT)?;
            let new_head = head_sha(repo_path)?;
            let undo = (new_head != old_head).then(|| UndoSpec::ResetBranch {
                branch: report.branch.clone(),
                sha: old_head.clone(),
            });
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::Pull {
                old_head,
                new_head,
                undo,
            })
        }
        SafeOp::Push => {
            // A1: the push mutates the remote — always confirmed.
            if confirmation != Confirmation::Granted {
                return confirmation_refused(on_event, &report, op.label());
            }
            // T1: force is a two-request gate; the lease keeps concurrent
            // upstream work safe (never bare `--force`).
            let forced = match force {
                ForceRequest::None => false,
                ForceRequest::Once => return Err(SafeOpError::ForceNeedsTwiceConfirm),
                ForceRequest::Twice => true,
            };
            // T2 pre-flight: a diverged branch would overwrite remote
            // work — refuse unless the twice-confirmed force owns it.
            if report.ahead > 0 && report.behind > 0 && !forced {
                refused(
                    on_event,
                    SafeOpError::Diverged {
                        ahead: report.ahead,
                        behind: report.behind,
                    },
                )?;
            }
            let branch = report.branch.clone();
            let output = if forced {
                run_git(
                    repo_path,
                    &["push", "--force-with-lease", "origin", &branch],
                    OP_TIMEOUT,
                )?
            } else if report.upstream.is_some() {
                run_git(
                    repo_path,
                    &["push", "--quiet", "origin", &branch],
                    OP_TIMEOUT,
                )?
            } else {
                run_git(
                    repo_path,
                    &["push", "--quiet", "--set-upstream", "origin", &branch],
                    OP_TIMEOUT,
                )?
            };
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::Push {
                branch,
                remote: "origin".to_string(),
                forced,
            })
        }
        SafeOp::CreateBranch { name } => {
            validate_branch_name(name)?;
            let at_sha = head_sha(repo_path)?;
            let output = run_git(repo_path, &["branch", name], OP_TIMEOUT)?;
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::BranchCreated {
                name: name.clone(),
                at_sha,
            })
        }
        SafeOp::StashPush { message } => {
            // A1: the stash mutates the working tree — confirmed.
            if confirmation != Confirmation::Granted {
                return confirmation_refused(on_event, &report, op.label());
            }
            let output = if message.trim().is_empty() {
                run_git(repo_path, &["stash", "push", "--quiet"], OP_TIMEOUT)?
            } else {
                run_git(
                    repo_path,
                    &["stash", "push", "--quiet", "--message", message.trim()],
                    OP_TIMEOUT,
                )?
            };
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::Stashed {
                undo: UndoSpec::StashPop,
            })
        }
        SafeOp::Checkout { target } => {
            // A1: the checkout moves HEAD — confirmed; the dirty tracked
            // tree makes it a data-loss risk — refused before git runs.
            if confirmation != Confirmation::Granted {
                return confirmation_refused(on_event, &report, op.label());
            }
            if report.has_tracked_changes() {
                refused(
                    on_event,
                    SafeOpError::Git(
                        "checkout refuses a dirty tracked tree — stash or commit first".into(),
                    ),
                )?;
            }
            validate_branch_name(target)?;
            let from = report.branch.clone();
            let output = run_git(repo_path, &["checkout", "--quiet", target], OP_TIMEOUT)?;
            on_event(SafeOpEvent::Completed {
                summary: summary_for(op.label(), &output),
            });
            Ok(SafeOpOutcome::CheckedOut {
                to: target.clone(),
                undo: UndoSpec::CheckoutBack {
                    branch: from.clone(),
                },
                from,
            })
        }
    }
}

/// Runs the inverse action one completed op returned (A1). The undo is
/// itself destructive — it demands the same explicit confirmation.
///
/// # Errors
///
/// [`SafeOpError`] per the taxonomy.
pub fn run_undo(
    repo_path: &Path,
    spec: &UndoSpec,
    confirmation: Confirmation,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(SafeOpEvent),
) -> Result<SafeOpOutcome, SafeOpError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(SafeOpError::Cancelled);
    }
    on_event(SafeOpEvent::Started { op: "undo" });
    let report = preflight_report(repo_path).map_err(|err| SafeOpError::Git(err.to_string()))?;
    on_event(SafeOpEvent::Preflight {
        report: report.clone(),
    });
    if confirmation != Confirmation::Granted {
        return confirmation_refused(on_event, &report, spec.label());
    }
    let output = match spec {
        UndoSpec::CheckoutBack { branch } => {
            validate_branch_name(branch)?;
            run_git(repo_path, &["checkout", "--quiet", branch], OP_TIMEOUT)?
        }
        UndoSpec::StashPop => run_git(repo_path, &["stash", "pop", "--quiet"], OP_TIMEOUT)?,
        UndoSpec::ResetBranch { branch, sha } => {
            // The pre-pull head git's reflog recorded; `--hard` is the
            // only inverse of a fast-forward pull and rides the explicit
            // confirmation (INV-12).
            let _ = branch;
            run_git(repo_path, &["reset", "--hard", "--quiet", sha], OP_TIMEOUT)?
        }
    };
    on_event(SafeOpEvent::Completed {
        summary: summary_for("undo", &output),
    });
    Ok(SafeOpOutcome::Undone { spec: spec.clone() })
}

/// Emits the refusal event and returns the typed error (the cockpit
/// renders the reason from the event even when the result is dropped).
fn refused(on_event: &mut dyn FnMut(SafeOpEvent), error: SafeOpError) -> Result<(), SafeOpError> {
    on_event(SafeOpEvent::Refused {
        reason: error.to_string(),
    });
    Err(error)
}

/// The confirmation refusal carrying the report (A1).
fn confirmation_refused(
    on_event: &mut dyn FnMut(SafeOpEvent),
    report: &PreflightReport,
    action: &'static str,
) -> Result<SafeOpOutcome, SafeOpError> {
    on_event(SafeOpEvent::Refused {
        reason: format!("{action} needs an explicit confirmation"),
    });
    Err(SafeOpError::ConfirmationRequired {
        report: report.clone(),
        action,
    })
}

/// The completed-event summary: the op plus the git output (hooks ride
/// git's stdout/stderr, A2), truncated to the toast budget (INV-13).
fn summary_for(op: &str, output: &str) -> String {
    let mut summary = format!("{op}: {}", output.trim());
    if summary.len() > 280 {
        let mut cut = 280;
        while !summary.is_char_boundary(cut) {
            cut -= 1;
        }
        summary.truncate(cut);
        summary.push('…');
    }
    summary
}

/// Rejects the names git's own CLI would misread before any subprocess
/// runs (T1: sanitized invocations).
fn validate_branch_name(name: &str) -> Result<(), SafeOpError> {
    let invalid = name.is_empty()
        || name.starts_with('-')
        || name.chars().any(char::is_whitespace)
        || name.contains("..")
        || name.ends_with('/')
        || name.contains("//")
        || name.to_lowercase().ends_with(".lock")
        || name
            .chars()
            .any(|c| matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'));
    if invalid {
        return Err(SafeOpError::InvalidBranch(name.to_string()));
    }
    Ok(())
}

/// The current HEAD sha (abbreviated, the dashboard's form).
fn head_sha(repo_path: &Path) -> Result<String, SafeOpError> {
    let sha = run_git(repo_path, &["rev-parse", "--short=7", "HEAD"], OP_TIMEOUT)?;
    Ok(sha.trim().to_string())
}

/// Runs one `git` subprocess under the hard deadline with the sanitized
/// environment (T1): only the variables git and its hooks legitimately
/// need ride along — every caller variable (and any hostile `GIT_*`
/// override such as `GIT_DIR`) is dropped, and prompts are disabled so an
/// operation can never hang on a credential question.
fn run_git(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, SafeOpError> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for kept in ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"] {
        if let Ok(value) = std::env::var(kept) {
            cmd.env(kept, value);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    let output = crate::worktrees::run_with_timeout(cmd, timeout).ok_or_else(|| {
        SafeOpError::Git(format!("git {args:?} exceeded the {timeout:?} deadline"))
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(SafeOpError::Git(format!(
            "git {args:?} failed: {}",
            stderr.trim()
        )));
    }
    // Hooks report on both streams (A2); the combined output rides the
    // completed event's summary.
    Ok(if stderr.trim().is_empty() {
        stdout
    } else {
        format!("{stdout}\n{stderr}")
    })
}
