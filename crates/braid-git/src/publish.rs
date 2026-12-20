//! The M143 publish pipeline (`docs/milestones/M143.md`): the one-click
//! path from a reviewed artifact to a commit, a push and an opened PR,
//! with provenance attached.
//!
//! > **T1.** Generate branch/commit/PR drafts (M84), push with the forge
//! > credentials, open PR with labels/assignees defaults, attach
//! > provenance (agent, platform, conversation link, artifact hash).
//! > **T2.** Respect commit signing config (gpg/ssh); dry-run mode;
//! > confirmations for pushing to protected branches.
//! > **T3.** Add `Co-authored-by`/trailer option for agent attribution
//! > (configurable, off by default).
//!
//! ## Trust boundary (INV-11 / INV-12)
//!
//! The pipeline mutates only the isolated worktree the M140 apply
//! created (never the user's checkout), pushes to the remote `origin`
//! the repo already has, and demands an explicit
//! [`PublishOptions::confirm_protected`] before any configured protected
//! branch moves (A2). The forge side is a write seam —
//! [`crate::forge_write::ForgePrCreate`] — the provider implements; a
//! `401` surfaces as the typed auth error with the re-auth hint (A2).
//!
//! INV-01: the git subprocess work is blocking — async callers wrap the
//! whole pipeline in `spawn_blocking` (the forge call stays async
//! through the trait).

use crate::forge::ForgeError;
use crate::forge_write::{ForgePrCreate, ForgePrDraft};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The hard deadline one `git` subprocess may take (the safe-operations
/// convention).
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// The publish configuration (T1/T2/T3). Labels/assignees default empty;
/// the trailer defaults off (T3).
pub struct PublishOptions<'a> {
    /// The main repository (remote detection, config, protected gate).
    pub repo: &'a Path,
    /// The isolated worktree the artifact applied into (M140's mapping).
    pub worktree: &'a Path,
    /// The artifact branch (the push/PR head).
    pub branch: &'a str,
    /// The PR base branch.
    pub base_branch: &'a str,
    /// The PR title (the M84 draft's subject).
    pub title: &'a str,
    /// The PR body (the M84 draft's body; the provenance footer is
    /// appended).
    pub body: &'a str,
    /// The PR labels (T1 defaults; provider permitting).
    pub pr_labels: Vec<String>,
    /// The PR assignees (T1 defaults; provider permitting).
    pub pr_assignees: Vec<String>,
    /// The attribution trailer (T3, e.g. `Co-authored-by: Braid Agent
    /// <agent@contextbraid.local>`); `None` keeps the apply commit's
    /// message untouched.
    pub trailer: Option<String>,
    /// The drafted commit message to amend the tip with (the M84
    /// draft); `None` keeps the apply commit's message.
    pub amend_message: Option<String>,
    /// Plan everything, touch nothing (T2).
    pub dry_run: bool,
    /// The explicit confirmation a protected-branch push demands (T2).
    pub confirm_protected: bool,
    /// The configured protected branches (T2).
    pub protected_branches: Vec<String>,
    /// The forge repository ref (T1: resolved from `origin` in
    /// production; a caller may inject it — fixture forges, per-host
    /// overrides).
    pub forge_ref: Option<crate::forge::ForgeRepoRef>,
}

/// The publish outcome (T1/T2): what moved, what it cost, and the forge
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishOutcome {
    /// The branch tip after the optional amend (the pushed sha).
    pub commit_sha: String,
    /// Whether the push ran (`false` for dry runs and refusals handled
    /// by the caller).
    pub pushed: bool,
    /// The created PR number (0 when none was created — dry run).
    pub pr_number: u64,
    /// The created PR's web URL (empty on dry run).
    pub pr_url: String,
    /// The repo's commit-signing configuration as observed (T2: gpg /
    /// ssh / unsigned) — respected, never overridden.
    pub signing: String,
    /// Whether this was a dry run (T2).
    pub dry_run: bool,
    /// The provenance footer the body carried (T1).
    pub provenance: String,
}

/// **T1** — the provenance footer: a visible, structured block the PR
/// body carries so reviewers see what produced the change. Content-free
/// by design (ids and links only — the M144 A2 principle).
#[must_use]
pub fn provenance_footer(
    artifact_sha: &str,
    session: &str,
    platform: &str,
    conversation: &str,
) -> String {
    format!(
        "Braid provenance (do not remove):\n- artifact: {artifact_sha}\n- session: {session}\n- platform: {platform}\n- conversation: {conversation}"
    )
}

/// **T1/T2** — the publish pipeline: amend (optional) → protected gate
/// → push → PR create → outcome. Dry runs stop before the first side
/// effect and report the plan (T2).
///
/// # Errors
///
/// Actionable errors per A2: the protected-branch refusal names the
/// branch, the forge auth failure carries the re-auth hint, and a
/// rejecting pre-receive hook surfaces its own stderr.
pub async fn publish_artifact(
    options: &PublishOptions<'_>,
    forge: &dyn ForgePrCreate,
) -> Result<PublishOutcome> {
    // Honest input checks before any effect.
    if !options.worktree.is_dir() {
        bail!(
            "E3004: the worktree {} does not exist — the artifact must apply first (M140)",
            options.worktree.display()
        );
    }
    if options.branch.trim().is_empty() || options.base_branch.trim().is_empty() {
        bail!("E3004: the publish needs a head and a base branch");
    }

    // T2 signing: observe the repo's config, never override it. The
    // amend/push inherit whatever the user configured (gpg/ssh).
    let signing = commit_signing(options.repo);
    if options.dry_run {
        return Ok(PublishOutcome {
            commit_sha: current_tip(options.worktree)?,
            pushed: false,
            pr_number: 0,
            pr_url: String::new(),
            signing,
            dry_run: true,
            provenance: String::new(),
        });
    }

    // T2 protected gate: before the amend or push moves anything.
    let protected = options
        .protected_branches
        .iter()
        .any(|name| name == options.branch || name == options.base_branch);
    if protected && !options.confirm_protected {
        bail!(
            "refusing to publish the protected branch {} — rerun with confirm_protected (pushes to protected branches demand an explicit confirmation)",
            if options
                .protected_branches
                .iter()
                .any(|name| name == options.branch)
            {
                options.branch
            } else {
                options.base_branch
            }
        );
    }

    // The optional amend: the drafted message (M84) plus the T3 trailer
    // ride the tip. The worktree is clean (the apply committed), so the
    // amend is a pure message change on an unpublished branch.
    if options.amend_message.is_some() || options.trailer.is_some() {
        let mut message = options.amend_message.clone().unwrap_or_default();
        if let Some(trailer) = &options.trailer {
            if !message.ends_with('\n') && !message.is_empty() {
                message.push('\n');
            }
            message.push_str(trailer);
            message.push('\n');
        }
        let empty = message.trim().is_empty();
        if !empty {
            run_git(
                options.worktree,
                &[
                    "commit",
                    "--amend",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    message.trim_end(),
                ],
                "the commit amend failed (hooks report on both streams)",
            )
            .with_context(|| {
                format!(
                    "amending the artifact branch {} in {}",
                    options.branch,
                    options.worktree.display()
                )
            })?;
        }
    }
    let commit_sha = current_tip(options.worktree)?;

    // The push (T1: "push with the forge credentials" — the repo's own
    // remote config carries them; GIT_TERMINAL_PROMPT stays 0 so a
    // missing credential fails instead of hanging).
    run_git(
        options.worktree,
        &[
            "push",
            "--quiet",
            "--set-upstream",
            "origin",
            options.branch,
        ],
        "the push failed (a rejecting pre-receive hook's message is below; auth failures say so too)",
    )
    .with_context(|| {
        format!(
            "pushing {} to origin — the push refused; check the remote's hooks and your push credential",
            options.branch
        )
    })?;

    // The PR (T1): the forge's create seam; the provider's typed errors
    // surface as-is (A2: auth failures are actionable through the forge
    // vocabulary).
    let provenance = provenance_footer(
        &commit_sha,
        &session_from_branch(options.branch),
        "contextbraid",
        "(the artifact's session link)",
    );
    let body = format!("{}\n\n{provenance}", options.body);
    let draft = ForgePrDraft {
        head: options.branch.to_string(),
        base: options.base_branch.to_string(),
        title: options.title.to_string(),
        body,
        draft_pr: false,
        labels: options.pr_labels.clone(),
        assignees: options.pr_assignees.clone(),
    };
    let repo_ref = match &options.forge_ref {
        Some(reference) => reference.clone(),
        None => forge_repo_ref(options.repo)?,
    };
    let created = forge
        .create_pull_request(&repo_ref, &draft)
        .await
        .map_err(actionable_forge_error)?;
    Ok(PublishOutcome {
        commit_sha,
        pushed: true,
        pr_number: created.number,
        pr_url: created.html_url,
        signing,
        dry_run: false,
        provenance,
    })
}

/// The actionable forge failure (A2): the typed error keeps its
/// vocabulary; the message adds the next step.
fn actionable_forge_error(error: ForgeError) -> anyhow::Error {
    match error {
        ForgeError::Auth => anyhow::anyhow!(
            "forge auth failed — the push landed, the PR did not; re-authenticate the forge credential (M74 vault / forge login) and retry the publish"
        ),
        ForgeError::RateLimit { .. } => anyhow::anyhow!(
            "forge rate limited — the push landed, the PR did not; retry after the cooldown"
        ),
        ForgeError::Network(_) => anyhow::anyhow!(
            "forge unreachable — the push landed, the PR did not; check connectivity and retry"
        ),
        other => anyhow::anyhow!(
            "forge refused the PR create ({other}) — the push landed, the PR did not; inspect the forge error"
        ),
    }
}

/// The [`ForgeRepoRef`] the publish targets, parsed from the repo's
/// `origin` remote (the fixture forge answers `/repos/o/r/pulls`).
fn forge_repo_ref(repo: &Path) -> Result<crate::forge::ForgeRepoRef> {
    let remote = run_git(
        repo,
        &["remote", "get-url", "origin"],
        "reading the origin remote",
    )?;
    crate::forge_registry::parse_remote_for_registry(remote.trim())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "the origin remote ({}) does not resolve to a forge repository — publish needs a forge-backed remote",
                remote.trim()
            )
        })
}

/// The session slug from the `braid/<session>/<short>` branch (the
/// provenance's conversation anchor).
fn session_from_branch(branch: &str) -> String {
    branch
        .strip_prefix("braid/")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(branch)
        .to_string()
}

/// The repo's commit-signing configuration as data (T2: "respect commit
/// signing config (gpg/ssh)").
fn commit_signing(repo: &Path) -> String {
    let gpg = match run_git_quiet(repo, &["config", "--get", "commit.gpgsign"]) {
        Ok(value) => value.trim().to_lowercase() == "true",
        Err(_) => false,
    };
    let gpg_format = match run_git_quiet(repo, &["config", "--get", "gpg.format"]) {
        Ok(value) => value.trim().to_lowercase(),
        Err(_) => String::new(),
    };
    if gpg && gpg_format == "ssh" {
        "ssh".to_string()
    } else if gpg {
        "gpg".to_string()
    } else {
        "unsigned".to_string()
    }
}

/// The worktree's current tip.
fn current_tip(worktree: &Path) -> Result<String> {
    Ok(
        run_git(worktree, &["rev-parse", "HEAD"], "reading the tip")?
            .trim()
            .to_string(),
    )
}

/// Runs one `git` subprocess under the hard deadline with the
/// scrubbed-env tier (the safe-operations convention: only the allowlist
/// rides along, prompts disabled, `stdin` nulled so nothing the artifact
/// carries can feed the process). Failures carry `why` + stderr (A2).
fn run_git(dir: &Path, args: &[&str], why: &str) -> Result<String> {
    let output = run_git_output(dir, args).ok_or_else(|| {
        anyhow::anyhow!("{why}: git {args:?} exceeded the {GIT_TIMEOUT:?} deadline")
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        bail!("{why}: git {args:?} failed: {stderr}");
    }
    Ok(stdout)
}

/// The quiet twin (config probes: an absent value is data, not an
/// error).
fn run_git_quiet(dir: &Path, args: &[&str]) -> Result<String> {
    run_git(dir, args, "reading the git config")
}

/// The scrubbed, deadline-bounded runner (the M142/M82 tier).
fn run_git_output(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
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
    let mut child = cmd.spawn().ok()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if started.elapsed() >= GIT_TIMEOUT {
                    // best-effort teardown: the child is being killed on timeout, an error here is not actionable (M29 T2)
                    let _ = child.kill();
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
    child.wait_with_output().ok()
}

/// The worktree path helper the CLI render uses (kept pub for the
/// command surface's readability).
#[must_use]
pub fn worktree_hint(repo: &Path) -> PathBuf {
    repo.join("…braid worktrees")
}
