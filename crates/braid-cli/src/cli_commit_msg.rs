//! The `braid commit-msg` subcommand (M84 T3, `docs/milestones/M84.md`):
//! "Provide editable draft UI and CLI `braid commit-msg`."
//!
//! The CLI arm prints the editable draft the cockpit's apply step (M143)
//! consumes too: the subject and body follow the repo's detected
//! conventions (T1) over the staged/working change set (T2's summarizer)
//! or an explicit rev range (the M83 diff service). Everything is local —
//! A2 "No network call is made" — and the draft is advisory text the user
//! edits before committing (INV-12: nothing is applied without review).

use anyhow::Result;
use braid_git::diff::{DiffRequest, DiffService};
use braid_git::draft::{DraftInput, detect_conventions, draft_commit, draft_pr, working_changes};
use clap::Parser;
use std::path::{Path, PathBuf};

/// The `braid commit-msg` argument surface (T3).
#[derive(Debug, Parser)]
#[command(
    name = "braid commit-msg",
    about = "Draft a conventional commit message from the staged changes"
)]
pub struct CommitMsgArgs {
    /// The repository to draft for (defaults to the current directory).
    #[arg(long, global = true, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub repo: Option<PathBuf>,
    /// Draft the pull-request description instead of the commit message.
    #[arg(long, global = true)]
    pub pr: bool,
    /// Emit the draft as JSON (subject/title, body, groups).
    #[arg(long, global = true)]
    pub json: bool,
    /// The source revision of the range to summarize (tree-pair path);
    /// defaults to the staged/working state.
    #[arg(long, global = true, value_name = "REV")]
    pub base: Option<String>,
    /// The destination revision of the range (default `HEAD`).
    #[arg(long, global = true, value_name = "REV")]
    pub to: Option<String>,
}

/// Runs the `braid commit-msg` invocation.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any repository read failure.
pub fn run_commit_msg_command(args: &[String]) -> Result<()> {
    let parsed: Vec<String> = std::iter::once("commit-msg".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = CommitMsgArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let repo = args
        .repo
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let conventions = detect_conventions(&repo)?;
    let input = draft_input(&repo, &args)?;
    if args.pr {
        let pr = draft_pr(&input, &conventions);
        if args.json {
            println!(
                "{}",
                serde_json::json!({ "title": pr.title, "body": pr.body })
            );
        } else {
            println!("{}", pr.title);
            println!();
            println!("{}", pr.body);
        }
        return Ok(());
    }
    let draft = draft_commit(&input, &conventions, None);
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "subject": draft.subject,
                "body": draft.body,
                "stats": draft.stats_text(),
                "groups": draft.groups.iter().map(|group| serde_json::json!({
                    "scope": group.scope,
                    "files": group.files,
                })).collect::<Vec<_>>(),
            })
        );
    } else {
        println!("{}", draft.subject);
        println!();
        println!("{}", draft.body);
    }
    Ok(())
}

/// Builds the [`DraftInput`] from the invocation: the staged/working state
/// by default (T3's "what am I about to commit"), or the tree-pair diff
/// over the M83 service when an explicit range is requested.
fn draft_input(repo: &Path, args: &CommitMsgArgs) -> Result<DraftInput> {
    match (&args.base, &args.to) {
        (None, None) => working_changes(repo),
        (base, to) => {
            let from = base.clone().unwrap_or_else(|| "HEAD".to_string());
            let to = to.clone().unwrap_or_else(|| "HEAD".to_string());
            let result =
                DiffService::global().diff_trees(repo, &from, &to, DiffRequest::default())?;
            let cfg = braid_model::issues::IssueLinkConfig::default();
            let branch = format!("{from}..{to}");
            let issues = braid_model::issues::parse_issue_keys(&branch, &cfg);
            let files = result
                .files
                .iter()
                .map(|file| braid_git::draft::DraftFileChange {
                    path: file.path.clone(),
                    kind: file.kind,
                })
                .take(braid_git::draft::MAX_DRAFT_FILES)
                .collect();
            Ok(DraftInput {
                branch,
                issues,
                files,
                additions: result.stats.additions,
                deletions: result.stats.deletions,
            })
        }
    }
}
