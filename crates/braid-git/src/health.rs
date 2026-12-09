//! Repository health signals and the local secret scanner (M85,
//! `docs/milestones/M85.md`): "Warn about risky repo states that agents
//! commonly create: committed secrets, huge files, missing ignores,
//! conflict markers."
//!
//! Plan contracts (quoted for plan-fidelity):
//! - **T1** — "Local scanner (gitleaks-style rules + entropy) over diffs
//!   and artifacts, with allow-list and baseline; scan only changed
//!   content." The rule set mirrors the gitleaks rule names (AWS access
//!   keys, GitHub/GitLab/Slack/OpenAI/Google tokens, private-key headers,
//!   Slack webhooks) plus a keyword+entropy assignment rule for everything
//!   else; the scan consumes the M83 [`crate::diff`] change set (added
//!   lines only — unchanged content is never read) or a raw artifact body
//!   ([`scan_text`]); findings are suppressible per rule/path/line
//!   ([`AllowListEntry`]) and per fingerprint baseline ([`ScanOptions
//!   ::baseline`]).
//! - **T2** — "Health checks: untracked large files, missing `.gitignore`
//!   entries, stale branches, LFS misconfiguration, merge-conflict
//!   markers." Every check is bounded (INV-13): the untracked walk caps
//!   the reported files, the branch walk caps at `MAX_BRANCH_CHECKS`,
//!   the LFS walk caps at `MAX_LFS_TREE_ENTRIES`, and the scan itself is
//!   byte- and finding-capped (A2).
//! - **T3** — "Surface as repo badges and as gating checks in the apply
//!   flow (M140)." The data source is this module's [`HealthReport`]; the
//!   wire surface is the daemon's `repo.health` method (the badge source
//!   until M139's UI lands), and the apply-flow gating rides M140.
//! - **A1** — "A planted secret in a fixture diff is detected with ≥ 95 %
//!   recall and < 2 % false positives on the benchmark set." Pinned by
//!   `tests/repo_health.rs` over the 20-rule-family corpus.
//! - **A2** — "Scanning is bounded (time/size) and runs off the main
//!   snapshot path." The bounds are [`ScanOptions::max_bytes_per_file`]
//!   and [`MAX_FINDINGS`]; the daemon handler runs it in
//!   `spawn_blocking` (INV-01).
//!
//! Findings never carry the secret: they hold the rule id, the location,
//! a fingerprint of the matched line (for the baseline) and a masked
//! preview (INV-08/INV-11: untrusted content is data, the report is safe
//! to render and persist).

use std::path::Path;

pub use crate::health_secrets::{
    AllowListEntry, MAX_FINDINGS, MAX_SCAN_BYTES, ScanOptions, ScanStats, SecretFinding,
    SecretRule, fingerprint, scan_diff, scan_text,
};
pub use crate::health_signals::{
    HealthSignal, HealthSignalKind, UNTRACKED_LARGE_BYTES, repo_health,
};

/// One health evaluation: the secret findings (T1) plus the repository
/// signals (T2) and the scan evidence (A2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthReport {
    pub findings: Vec<SecretFinding>,
    pub signals: Vec<HealthSignal>,
    pub stats: ScanStats,
}

/// The composed health report the `repo.health` method serves (T3): the
/// T1 secret scan over the changed content of `from` → `to` (rev-specs;
/// `from` defaults to `HEAD~1`, the empty tree for single-commit
/// repositories, and `to` defaults to `HEAD`) plus the T2 working-tree
/// checks. One call, one bounded report (A2).
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable repository or a rev
/// spec does not resolve.
pub fn repo_health_report(repo_path: &Path, from: &str, to: &str) -> anyhow::Result<HealthReport> {
    let options = ScanOptions::default();
    let mut report = repo_health(repo_path, &options)?;
    let to_spec = if to.trim().is_empty() {
        "HEAD"
    } else {
        to.trim()
    };
    let from_spec = if from.trim().is_empty() {
        default_from(repo_path)
    } else {
        from.trim()
    };
    let shared = crate::diff::DiffService::global().diff_trees(
        repo_path,
        from_spec,
        to_spec,
        crate::diff::DiffRequest::patched(),
    )?;
    let diff = std::sync::Arc::try_unwrap(shared).unwrap_or_else(|shared| (*shared).clone());
    let scanned = scan_diff(&diff, &options);
    report.findings.extend(scanned.findings);
    report.signals.extend(scanned.signals);
    report.stats.files_scanned += scanned.stats.files_scanned;
    report.stats.lines_scanned += scanned.stats.lines_scanned;
    report.stats.bytes_scanned += scanned.stats.bytes_scanned;
    report.stats.skipped_oversized += scanned.stats.skipped_oversized;
    report.stats.truncated |= scanned.stats.truncated;
    Ok(report)
}

/// The default source rev: `HEAD~1` when it resolves, the empty tree
/// (which diffs every committed file) for single-commit repositories.
fn default_from(repo_path: &Path) -> &'static str {
    let resolves = gix::discover(repo_path).is_ok_and(|repo| {
        repo.rev_parse_single(bstr::BStr::new(b"HEAD~1"))
            .map(gix::Id::detach)
            .is_ok()
    });
    if resolves { "HEAD~1" } else { "" }
}
