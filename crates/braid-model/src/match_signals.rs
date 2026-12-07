//! The M68 path-signal matcher (`docs/milestones/M68.md` T2): tabs bind
//! to the right worktree through filesystem-location evidence. Split
//! from `matching.rs` by the M1 A3 source-file budget.

use crate::domain::TabContextPayload;
use std::path::PathBuf;

/// M68 T2 (`docs/milestones/M68.md`): "Map editor windows, terminals and
/// browser tabs to the right worktree via path/branch signals."
///
/// A tab whose URL or snippet mentions a candidate's repository path binds
/// to that candidate decisively — the filesystem location is the strongest
/// local evidence, and it disambiguates worktrees of one repository (their
/// paths differ even when the repo name is shared). Candidates with an
/// empty path (test corpora, name-only callers) never match, so the pinned
/// M0/M43 corpora are unaffected. Longer paths are tried first, so a
/// worktree path wins over its parent repository when both are mentioned.
#[must_use]
pub fn match_tab_by_path(tab: &TabContextPayload, repos: &[(String, PathBuf)]) -> Option<String> {
    let mut evidence = String::with_capacity(tab.url.len() + tab.context_snippet.len() + 1);
    evidence.push_str(&tab.url);
    evidence.push(' ');
    evidence.push_str(&tab.context_snippet);
    let evidence = evidence.replace("file://", " ");
    let mut candidates: Vec<&(String, PathBuf)> = repos
        .iter()
        .filter(|(_, p)| !p.as_os_str().is_empty())
        .collect();
    candidates.sort_by_key(|a| std::cmp::Reverse(a.1.as_os_str().len()));
    candidates.into_iter().find_map(|(name, path)| {
        let needle = path.to_string_lossy();
        (!needle.is_empty() && evidence.contains(needle.as_ref())).then(|| name.clone())
    })
}
