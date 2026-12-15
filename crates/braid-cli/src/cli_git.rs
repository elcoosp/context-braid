//! The `braid git` subcommand (M82 T3/T4, `docs/milestones/M82.md`):
//! "Expose via CLI/Raycast/app with consistent confirmation UX" and
//! "Audit log of actions in the store."
//!
//! The confirmation UX is the cockpit's: destructive operations (push,
//! stash, checkout, the undo itself) demand the explicit `--yes` (A1),
//! the force push must be requested twice (`--force --force`, T1), the
//! pre-flight facts and the progress events print as they happen (T2),
//! and every action — completed or refused — is recorded through the
//! M12 store's event log (`kind: git.safe_op`), so `braid git --list`
//! renders the audit trail the daemon persisted.

use anyhow::Result;
use braid_git::safe_ops::{
    Confirmation, ForceRequest, SafeOp, SafeOpAudit, SafeOpAuditRecord, SafeOpError, SafeOpEvent,
    SafeOpOutcome, UndoSpec, now_ms, run_op, run_undo,
};
use braid_store::{BraidStore, StoredEvent};
use clap::Parser;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// The store event-log kind every safe-op audit record carries (T3).
pub const AUDIT_KIND: &str = "git.safe_op";

/// The audit seam wired onto the M12 store (T3): records land in the
/// bounded event log, reads map the events back onto the typed record.
pub struct StoreAudit {
    store: Arc<Mutex<Box<dyn BraidStore>>>,
}

impl StoreAudit {
    /// One adapter over any [`BraidStore`] (SQLite in production, the
    /// in-memory store in tests — M12 T3).
    #[must_use]
    pub fn new(store: Arc<Mutex<Box<dyn BraidStore>>>) -> Self {
        Self { store }
    }

    /// The subject line one audit record round-trips through (the event
    /// log's single string column).
    fn subject(record: &SafeOpAuditRecord) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            record.op, record.status, record.repo, record.detail
        )
    }

    /// Parses one subject line back onto the record fields (an unparsable
    /// line — from an older daemon — keeps the raw subject as the op name,
    /// never guessed).
    fn parse(event: &StoredEvent) -> SafeOpAuditRecord {
        let parts: Vec<&str> = event.subject.split('\u{1f}').collect();
        if parts.len() == 4 {
            SafeOpAuditRecord {
                at_ms: event.at_ms,
                op: parts[0].to_string(),
                status: parts[1].to_string(),
                repo: parts[2].to_string(),
                detail: parts[3].to_string(),
            }
        } else {
            SafeOpAuditRecord {
                at_ms: event.at_ms,
                op: event.subject.clone(),
                status: "recorded".to_string(),
                repo: String::new(),
                detail: String::new(),
            }
        }
    }
}

impl SafeOpAudit for StoreAudit {
    fn record_op(&self, record: &SafeOpAuditRecord) -> anyhow::Result<()> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        store
            .record_event(AUDIT_KIND, &Self::subject(record), record.at_ms)
            .map(|_| ())
    }

    fn recent_ops(&self, limit: usize) -> anyhow::Result<Vec<SafeOpAuditRecord>> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        Ok(store
            .recent_events(limit)?
            .into_iter()
            .filter(|event| event.kind == AUDIT_KIND)
            .map(|event| Self::parse(&event))
            .collect())
    }
}

/// The `braid git` argument surface (T4): one parser per operation, the
/// shared confirmation flags, and the audit list.
#[derive(Debug, Parser)]
#[command(name = "braid git", about = "Safe git operations from the cockpit")]
pub struct GitArgs {
    /// The repository to operate on (defaults to the current directory).
    #[arg(long, global = true)]
    pub repo: Option<PathBuf>,
    /// The explicit confirmation the destructive operations demand (A1).
    #[arg(long, global = true)]
    pub yes: bool,
    /// The force request — `--force --force` is the double confirmation
    /// T1 demands; a single `--force` always refuses.
    #[arg(long, action = clap::ArgAction::Count, global = true)]
    pub force: u8,
    /// The recent audit entries (T3) instead of an operation.
    #[arg(long, global = true)]
    pub list: bool,
    /// The branch/commit a checkout targets.
    pub target: Option<String>,
    /// The name a `branch` creates.
    #[arg(long)]
    pub name: Option<String>,
    /// The message a `stash` carries.
    #[arg(long)]
    pub message: Option<String>,
}

/// The operation word the invocation carries (positional `target`
/// collides with the operation word, so the word rides `target` for
/// `checkout` and the first positional otherwise).
fn operation_word(args: &GitArgs) -> Option<String> {
    if args.list {
        return None;
    }
    args.target
        .clone()
        .or_else(|| args.name.clone().map(|_| "branch".to_string()))
        .or_else(|| {
            if args.message.is_some() {
                Some("stash".to_string())
            } else {
                None
            }
        })
}

/// Builds the typed [`SafeOp`] from the invocation; `Err` carries the
/// usage message.
fn build_op(args: &GitArgs) -> anyhow::Result<SafeOp> {
    let word = operation_word(args).ok_or_else(|| {
        anyhow::anyhow!(
            "an operation is required (fetch|pull|push|branch|stash|checkout) or --list"
        )
    })?;
    match word.as_str() {
        "fetch" => Ok(SafeOp::Fetch),
        "pull" => Ok(SafeOp::PullFastForward),
        "push" => Ok(SafeOp::Push),
        "branch" => Ok(SafeOp::CreateBranch {
            name: args
                .name
                .clone()
                .or_else(|| args.target.clone())
                .ok_or_else(|| anyhow::anyhow!("branch needs --name <name>"))?,
        }),
        "stash" => Ok(SafeOp::StashPush {
            message: args.message.clone().unwrap_or_default(),
        }),
        "checkout" => Ok(SafeOp::Checkout {
            target: args
                .target
                .clone()
                .ok_or_else(|| anyhow::anyhow!("checkout needs a target branch"))?,
        }),
        other => Err(anyhow::anyhow!(
            "unknown operation {other:?} — fetch|pull|push|branch|stash|checkout"
        )),
    }
}

/// Runs the `braid git` invocation against the default store.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems, git failures and store failures;
/// the caller maps them onto the CLI exit codes.
pub fn run_git_command(args: &[String]) -> Result<()> {
    let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
    run_git_command_with_store(args, Arc::new(Mutex::new(Box::new(db))))
}

/// The injectable handler (tests run it against the in-memory store, M12
/// T3).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems, git failures and store failures.
pub fn run_git_command_with_store(
    args: &[String],
    store: Arc<Mutex<Box<dyn BraidStore>>>,
) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("git".to_string())
        .chain(args.iter().cloned())
        .collect();
    let git_args = GitArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let audit = StoreAudit::new(store);
    let cancel = AtomicBool::new(false);

    if git_args.list {
        for record in audit.recent_ops(20)? {
            println!(
                "{} op={} status={} {} {}",
                record.at_ms, record.op, record.status, record.repo, record.detail
            );
        }
        return Ok(());
    }

    let op = build_op(&git_args)?;
    let repo = git_args
        .repo
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let confirmation = if git_args.yes {
        Confirmation::Granted
    } else {
        Confirmation::Missing
    };
    let force = match git_args.force {
        0 => ForceRequest::None,
        1 => ForceRequest::Once,
        _ => ForceRequest::Twice,
    };

    let outcome = run_op(
        &repo,
        &op,
        confirmation,
        force,
        &cancel,
        &mut |event| match &event {
            SafeOpEvent::Started { op } => println!("▶ {op}"),
            SafeOpEvent::Preflight { report } => println!(
                "  pre-flight branch={} ahead={} behind={} dirty(staged={},unstaged={},untracked={})",
                report.branch,
                report.ahead,
                report.behind,
                report.dirty.staged,
                report.dirty.unstaged,
                report.dirty.untracked,
            ),
            SafeOpEvent::Completed { summary } => println!("  {summary}"),
            SafeOpEvent::Refused { reason } => println!("  refused: {reason}"),
        },
    );

    match outcome {
        Ok(outcome) => {
            audit_op(&audit, &repo, &outcome, "completed", String::new())?;
            if let Some(spec) = outcome.undo_spec() {
                println!("undo available: {} {}", repo.display(), undo_command(&spec));
            }
            Ok(())
        }
        Err(SafeOpError::ConfirmationRequired { action, .. }) => {
            audit_refused(&audit, &repo, op.label(), &format!("{action} needs --yes"))?;
            Err(anyhow::anyhow!(
                "{action} needs an explicit confirmation — rerun with --yes"
            ))
        }
        Err(SafeOpError::ForceNeedsTwiceConfirm) => {
            audit_refused(&audit, &repo, op.label(), "force requested once")?;
            Err(anyhow::anyhow!(
                "a force push must be requested twice — rerun with --force --force"
            ))
        }
        Err(SafeOpError::Cancelled) => {
            audit_refused(&audit, &repo, op.label(), "cancelled")?;
            Err(anyhow::anyhow!("cancelled"))
        }
        Err(
            err @ (SafeOpError::Diverged { .. }
            | SafeOpError::InvalidBranch(_)
            | SafeOpError::Git(_)),
        ) => {
            audit_refused(&audit, &repo, op.label(), &err.to_string())?;
            Err(err.into())
        }
    }
}

/// The refusal audit record (T3: refusals are actions too).
fn audit_refused(audit: &StoreAudit, repo: &Path, op: &str, detail: &str) -> anyhow::Result<()> {
    audit.record_op(&SafeOpAuditRecord {
        at_ms: now_ms(),
        repo: repo.display().to_string(),
        op: op.to_string(),
        status: "refused".to_string(),
        detail: detail.to_string(),
    })
}

/// The completed audit record (T3), with the undo label as the detail.
fn audit_op(
    audit: &StoreAudit,
    repo: &Path,
    outcome: &SafeOpOutcome,
    status: &str,
    detail: String,
) -> anyhow::Result<()> {
    let op = match outcome {
        SafeOpOutcome::Fetch { .. } => "fetch",
        SafeOpOutcome::Pull { .. } => "pull",
        SafeOpOutcome::Push { forced, .. } => {
            if *forced {
                "push (force-with-lease)"
            } else {
                "push"
            }
        }
        SafeOpOutcome::BranchCreated { .. } => "branch",
        SafeOpOutcome::Stashed { .. } => "stash",
        SafeOpOutcome::CheckedOut { .. } => "checkout",
        SafeOpOutcome::Undone { spec } => match spec {
            UndoSpec::CheckoutBack { .. } => "undo: checkout back",
            UndoSpec::StashPop => "undo: stash pop",
            UndoSpec::ResetBranch { .. } => "undo: reset to pre-pull head",
        },
    };
    audit.record_op(&SafeOpAuditRecord {
        at_ms: now_ms(),
        repo: repo.display().to_string(),
        op: op.to_string(),
        status: status.to_string(),
        detail,
    })
}

/// The exact `braid git undo` invocation for one spec (the data the
/// operation returned — the cockpit copies it verbatim; INV-12: the
/// previewable inverse).
#[must_use]
pub fn undo_command(spec: &UndoSpec) -> String {
    match spec {
        UndoSpec::StashPop => "braid git undo --stash-pop".to_string(),
        UndoSpec::CheckoutBack { branch } => {
            format!("braid git undo --checkout-back {branch}")
        }
        UndoSpec::ResetBranch { branch, sha } => {
            format!("braid git undo --reset {branch} {sha}")
        }
    }
}

/// The `braid git undo` handler (A1): runs the inverse action the
/// previous operation returned, with the same explicit confirmation and
/// the same audit trail.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems, git failures and store failures.
pub fn run_git_undo_command(args: &[String]) -> Result<()> {
    let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
    run_git_undo_command_with_store(args, Arc::new(Mutex::new(Box::new(db))))
}

/// The injectable undo handler (tests run it against the in-memory store).
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems, git failures and store failures.
pub fn run_git_undo_command_with_store(
    args: &[String],
    store: Arc<Mutex<Box<dyn BraidStore>>>,
) -> Result<()> {
    let mut spec: Option<UndoSpec> = None;
    let mut repo = None;
    let mut yes = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--stash-pop" => spec = Some(UndoSpec::StashPop),
            "--checkout-back" => {
                let branch = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--checkout-back needs a branch"))?;
                spec = Some(UndoSpec::CheckoutBack {
                    branch: branch.clone(),
                });
            }
            "--reset" => {
                let branch = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--reset needs a branch and a sha"))?;
                let sha = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--reset needs a branch and a sha"))?;
                spec = Some(UndoSpec::ResetBranch {
                    branch: branch.clone(),
                    sha: sha.clone(),
                });
            }
            "--repo" => repo = iter.next().map(PathBuf::from),
            "--yes" => yes = true,
            other if other.starts_with("--repo=") => {
                repo = Some(PathBuf::from(&other["--repo=".len()..]));
            }
            other => anyhow::bail!("unknown undo flag {other:?}"),
        }
    }
    let spec = spec.ok_or_else(|| {
        anyhow::anyhow!("an undo spec is required: --stash-pop | --checkout-back <branch> | --reset <branch> <sha>")
    })?;
    let repo =
        repo.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let (_db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
    let audit = StoreAudit::new(store);
    let cancel = AtomicBool::new(false);
    let outcome = run_undo(
        &repo,
        &spec,
        if yes {
            Confirmation::Granted
        } else {
            Confirmation::Missing
        },
        &cancel,
        &mut |event| match &event {
            SafeOpEvent::Started { op } => println!("▶ {op}"),
            SafeOpEvent::Preflight { report } => println!(
                "  pre-flight branch={} ahead={} behind={}",
                report.branch, report.ahead, report.behind,
            ),
            SafeOpEvent::Completed { summary } => println!("  {summary}"),
            SafeOpEvent::Refused { reason } => println!("  refused: {reason}"),
        },
    );
    match outcome {
        Ok(outcome) => {
            audit_op(&audit, &repo, &outcome, "completed", String::new())?;
            Ok(())
        }
        Err(SafeOpError::ConfirmationRequired { action, .. }) => {
            audit_refused(&audit, &repo, "undo", &format!("{action} needs --yes"))?;
            Err(anyhow::anyhow!(
                "{action} needs an explicit confirmation — rerun with --yes"
            ))
        }
        Err(
            err @ (SafeOpError::Diverged { .. }
            | SafeOpError::InvalidBranch(_)
            | SafeOpError::Git(_)),
        ) => {
            audit_refused(&audit, &repo, "undo", &err.to_string())?;
            Err(err.into())
        }
        Err(err) => Err(err.into()),
    }
}
