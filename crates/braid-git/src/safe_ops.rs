//! The safe git operations seam (M82, `docs/milestones/M82.md`): "Offer a
//! small, safe set of git actions (fetch, pull --ff-only, push, branch,
//! stash, checkout) with confirmations and undo."
//!
//! Plan contracts (quoted for plan-fidelity):
//! - **T1** — "Implement operations via `gix` where mature, otherwise
//!   `git` subprocess with sanitized env and timeouts; never run with
//!   `--force` unless explicitly requested twice." The pre-flight reads
//!   ride the M67 engine's pure gix state ([`crate::engine
//!   ::compute_git_state`]); the mutations run one short-lived `git`
//!   subprocess under a hard deadline, with a whitelisted environment
//!   (the caller's variables — and any hostile `GIT_DIR` override — never
//!   reach git or its hooks) and a typed `ForceRequest` gate.
//! - **T2** — "Pre-flight checks (dirty tree, divergence), progress
//!   events, cancellations; record reflog entries for undo." Every run
//!   emits [`SafeOpEvent`]s, honours the [`AtomicBool`] cancel flag
//!   between phases and returns the [`UndoSpec`] the undo action
//!   executes (git's own reflog carries the branch moves; the pull undo
//!   pins the pre-pull sha).
//! - **T3** — "Audit log of actions in the store." Callers record the
//!   [`SafeOpAuditRecord`] through the [`SafeOpAudit`] seam; the CLI
//!   wires it onto the M12 store's event log (`crates/braid-cli/src
//!   /cli_git.rs`), tests and the daemon use the bounded
//!   [`MemoryAudit`].
//! - **A1** — "Destructive operations require explicit confirmation and
//!   are reversible via the undo action where git permits." Push,
//!   checkout, stash and the undo itself refuse without
//!   [`Confirmation::Granted`], carrying the pre-flight report the
//!   cockpit renders; the undo specs round-trip the inverse operation.
//! - **A2** — "Operations on repos with hooks run hooks safely and
//!   report output." Hook output rides the completed event's summary;
//!   the sanitized env keeps the caller's environment out of the hook's.

use crate::engine::{DirtyBreakdown, InProgressOp, compute_git_state};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The hard deadline one `git` subprocess may take (T1: "timeouts").
const OP_TIMEOUT: Duration = Duration::from_secs(60);

/// INV-13: the in-memory audit log holds a bounded number of records.
const AUDIT_CAP: usize = 256;

/// One cockpit git action (M82 T1's list). `Checkout` names a branch;
/// `StashPush` carries the user's optional message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeOp {
    /// `git fetch` on the default remote (safe, no confirmation).
    Fetch,
    /// `git pull --ff-only` (refuses divergence — never a merge).
    PullFastForward,
    /// `git push` (always confirmed; force twice-confirmed, T1).
    Push,
    /// `git branch <name>` from HEAD (does not move HEAD).
    CreateBranch { name: String },
    /// `git stash push` (confirmed; undo pops).
    StashPush { message: String },
    /// `git checkout <target>` (confirmed; undo checks out the previous
    /// branch).
    Checkout { target: String },
}

impl SafeOp {
    /// The audit/op label.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::PullFastForward => "pull",
            Self::Push => "push",
            Self::CreateBranch { .. } => "branch",
            Self::StashPush { .. } => "stash",
            Self::Checkout { .. } => "checkout",
        }
    }
}

/// The explicit confirmation the cockpit collects (A1). `Missing` makes
/// every destructive op refuse with the pre-flight report attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    /// The user has not confirmed — destructive ops refuse.
    Missing,
    /// The user confirmed this specific action.
    Granted,
}

/// The force-push request level (T1: "never run with `--force` unless
/// explicitly requested twice").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForceRequest {
    /// A normal push.
    None,
    /// One request — still refused (the second one is the confirmation).
    Once,
    /// Confirmed twice — pushes with `--force-with-lease` (never bare
    /// `--force`: the lease keeps concurrent upstream work safe).
    Twice,
}

/// The facts a pre-flight computes (T2: dirty tree, divergence, in-progress
/// operation) — the same numbers the M67 engine already computes, so the
/// cockpit renders one consistent picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightReport {
    pub branch: String,
    pub head_sha: String,
    pub dirty: DirtyBreakdown,
    pub ahead: u32,
    pub behind: u32,
    pub upstream: Option<String>,
    pub in_progress: Option<InProgressOp>,
}

impl PreflightReport {
    /// Whether tracked (staged or unstaged) changes exist — the condition
    /// checkout and pull refuse on (untracked files are safe to carry).
    #[must_use]
    pub fn has_tracked_changes(&self) -> bool {
        self.dirty.staged > 0 || self.dirty.unstaged > 0
    }
}

/// The progress events (T2) the cockpit renders live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeOpEvent {
    /// The operation started.
    Started { op: &'static str },
    /// The pre-flight facts (before any mutation).
    Preflight { report: PreflightReport },
    /// The operation completed; the summary carries the git output (hooks
    /// included, A2).
    Completed { summary: String },
    /// The operation refused; the reason names the condition.
    Refused { reason: String },
}

/// The typed failure taxonomy (the cockpit renders these directly; the
/// refusals carry the pre-flight report instead of a bare string).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeOpError {
    /// A destructive op without [`Confirmation::Granted`] (A1); the report
    /// is what the confirmation dialog renders.
    ConfirmationRequired {
        report: PreflightReport,
        action: &'static str,
    },
    /// A force push requested once (T1: twice).
    ForceNeedsTwiceConfirm,
    /// Local and upstream both moved — a pull would merge and a push
    /// would overwrite.
    Diverged { ahead: u32, behind: u32 },
    /// The cancel flag was set between phases (T2).
    Cancelled,
    /// The branch name would make the git CLI misread it.
    InvalidBranch(String),
    /// The git subprocess failed (stderr included).
    Git(String),
}

impl std::fmt::Display for SafeOpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConfirmationRequired { action, .. } => {
                write!(f, "{action} needs an explicit confirmation")
            }
            Self::ForceNeedsTwiceConfirm => {
                write!(f, "a force push must be requested twice")
            }
            Self::Diverged { ahead, behind } => {
                write!(
                    f,
                    "diverged: {ahead} ahead, {behind} behind — pull or rebase first"
                )
            }
            Self::Cancelled => write!(f, "cancelled"),
            Self::InvalidBranch(name) => write!(f, "invalid branch name {name:?}"),
            Self::Git(detail) => write!(f, "git failed: {detail}"),
        }
    }
}

impl std::error::Error for SafeOpError {}

/// The inverse action a completed op returns (A1: "reversible via the
/// undo action where git permits") — data, so the cockpit can preview it
/// before running (INV-12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoSpec {
    /// Checkout moved HEAD — undo checks the previous branch back out.
    CheckoutBack { branch: String },
    /// A stash holds the working tree — undo pops it back.
    StashPop,
    /// A fast-forward pull moved the branch — undo resets it to the
    /// pre-pull sha git's reflog already recorded.
    ResetBranch { branch: String, sha: String },
}

impl UndoSpec {
    /// The cockpit's undo label.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::CheckoutBack { .. } => "checkout back",
            Self::StashPop => "stash pop",
            Self::ResetBranch { .. } => "reset to pre-pull head",
        }
    }
}

/// What one operation did — the audit record and the cockpit toast read
/// it; the undo spec rides the variants it applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeOpOutcome {
    /// The fetch completed.
    Fetch { remote: String, head_after: String },
    /// The fast-forward pull completed; the undo resets to `old_head`
    /// when HEAD moved.
    Pull {
        old_head: String,
        new_head: String,
        undo: Option<UndoSpec>,
    },
    /// The push completed.
    Push {
        branch: String,
        remote: String,
        forced: bool,
    },
    /// The branch was created (HEAD unmoved).
    BranchCreated { name: String, at_sha: String },
    /// The working tree was stashed; the undo pops it back.
    Stashed { undo: UndoSpec },
    /// HEAD moved to `to`; the undo checks out `from`.
    CheckedOut {
        from: String,
        to: String,
        undo: UndoSpec,
    },
    /// An undo ran (the spec names which inverse applied).
    Undone { spec: UndoSpec },
}

impl SafeOpOutcome {
    /// The undo action this outcome hands the cockpit (A1: "reversible
    /// via the undo action where git permits"); `None` when nothing
    /// reversible happened — a fetch, or a push (the remote changed: the
    /// outcome is flagged irreversible, INV-12).
    #[must_use]
    pub fn undo_spec(&self) -> Option<UndoSpec> {
        match self {
            Self::Fetch { .. }
            | Self::Push { .. }
            | Self::BranchCreated { .. }
            | Self::Undone { .. } => None,
            Self::Pull { undo, .. } => undo.clone(),
            Self::Stashed { undo } | Self::CheckedOut { undo, .. } => Some(undo.clone()),
        }
    }
}

/// The audit seam (T3): the store-backed implementation lives with the
/// CLI command; this trait keeps the operations decoupled from the store
/// crate so tests and the daemon record into memory.
pub trait SafeOpAudit: Send + Sync {
    /// Records one action (completed or refused).
    ///
    /// # Errors
    ///
    /// Returns the store's error when the record cannot persist.
    fn record_op(&self, record: &SafeOpAuditRecord) -> anyhow::Result<()>;
    /// The most recent records, newest first.
    ///
    /// # Errors
    ///
    /// Returns the store's error when the log cannot be read.
    fn recent_ops(&self, limit: usize) -> anyhow::Result<Vec<SafeOpAuditRecord>>;
}

/// One audit entry (T3): what ran, on which repository, with what result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeOpAuditRecord {
    pub at_ms: u64,
    pub repo: String,
    pub op: String,
    /// `completed` / `refused` / `cancelled`.
    pub status: String,
    pub detail: String,
}

/// The bounded in-memory audit log (tests and the doctor tooling; INV-13:
/// a full reset is the repo's own convention for capped maps).
#[derive(Default)]
pub struct MemoryAudit {
    records: Mutex<Vec<SafeOpAuditRecord>>,
}

impl MemoryAudit {
    /// An empty log.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl SafeOpAudit for MemoryAudit {
    fn record_op(&self, record: &SafeOpAuditRecord) -> anyhow::Result<()> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("audit log lock poisoned"))?;
        if records.len() >= AUDIT_CAP {
            records.clear(); // INV-13: bounded log, full reset is safe
        }
        records.push(record.clone());
        Ok(())
    }

    fn recent_ops(&self, limit: usize) -> anyhow::Result<Vec<SafeOpAuditRecord>> {
        let records = self
            .records
            .lock()
            .map_err(|_| anyhow::anyhow!("audit log lock poisoned"))?;
        Ok(records.iter().rev().take(limit).cloned().collect())
    }
}

/// The standalone pre-flight report (T2) — the cockpit renders it before
/// asking for confirmation.
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable non-bare repository.
pub fn preflight_report(repo_path: &Path) -> anyhow::Result<PreflightReport> {
    let state = compute_git_state(repo_path)?;
    Ok(PreflightReport {
        branch: state.branch,
        head_sha: state.head_sha,
        dirty: state.dirty,
        ahead: state.ahead,
        behind: state.behind,
        upstream: state.upstream,
        in_progress: state.in_progress,
    })
}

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

/// `SystemTime` now in epoch milliseconds (the audit timestamps).
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
