//! Mechanical M1 A3 split from `match_v2.rs` (the source-file budget,
//! `docs/milestones/M1.md` A3): the pure evidence helpers — the lowercased
//! evidence channels, the whole-word/leaf/owner-repo/branch matchers and
//! the recency decay — moved verbatim; the engine keeps its public paths.

use super::{EXTRA_WORD_WEIGHT, RECENCY_FLOOR, RECENCY_HALF_LIFE_HOURS};
use crate::domain::TabContextPayload;
use crate::issues::{IssueKey, IssueLinkConfig, parse_issue_keys};

/// Diminishing extra-hit bonus: the first extra hit counts fully, the
/// second half, further hits add nothing.
pub(super) fn hit_bonus(extra: usize) -> f64 {
    match extra {
        0 => 0.0,
        1 => EXTRA_WORD_WEIGHT,
        _ => EXTRA_WORD_WEIGHT * 1.5,
    }
}

/// Lowercased evidence channels for one tab.
pub(super) struct Evidence {
    pub(super) title: String,
    pub(super) snippet: String,
    pub(super) url: String,
    pub(super) branch: String,
    /// title + snippet + url, for cross-channel shapes (full paths,
    /// owner/repo mentions).
    pub(super) combined: String,
    /// The issue keys parsed from the *raw* branch text (M80 T3 — the
    /// tracker shape is uppercase, so the lowercased channel cannot carry
    /// it). Empty on branch-less tabs.
    pub(super) issue_keys: Vec<IssueKey>,
}

impl Evidence {
    pub(super) fn from_tab(tab: &TabContextPayload) -> Self {
        let title = tab.title.to_lowercase();
        let snippet = tab.context_snippet.to_lowercase();
        let url = tab.url.to_lowercase();
        let branch = tab.branch.as_deref().unwrap_or_default().to_lowercase();
        let mut combined = String::with_capacity(title.len() + snippet.len() + url.len() + 2);
        combined.push_str(&title);
        combined.push(' ');
        combined.push_str(&snippet);
        combined.push(' ');
        combined.push_str(&url);
        let issue_keys = parse_issue_keys(
            tab.branch.as_deref().unwrap_or_default(),
            &IssueLinkConfig::default(),
        );
        Self {
            title,
            snippet,
            url,
            branch,
            combined,
            issue_keys,
        }
    }
}

/// Whole-word occurrences of `needle` in `text` (the M0 boundary rule:
/// ASCII alphanumerics, `_` and `-` count as word characters).
pub(super) fn count_whole_word_matches(text: &str, needle: &str) -> usize {
    let bytes = text.as_bytes();
    let n_len = needle.len();
    if n_len == 0 || bytes.len() < n_len {
        return 0;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut count = 0;
    let mut pos = 0;
    while let Some(found) = text[pos..].find(needle) {
        let start = pos + found;
        let end = start + n_len;
        let left_ok = start == 0 || !is_word(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_word(bytes[end]);
        if left_ok && right_ok {
            count += 1;
        }
        pos = start + n_len;
    }
    count
}

/// Counts whitespace tokens whose last `/` segment is exactly `name`
/// (the M0 path-leaf rule: `open /repos/cli` or `github.com/d/cli` tail).
pub(super) fn count_leaf_path_hits(text: &str, name_lower: &str) -> usize {
    text.split_whitespace()
        .filter(|tok| {
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '-' && c != '_');
            clean
                .rsplit_once('/')
                .is_some_and(|(_, leaf)| leaf.trim_matches('.') == name_lower)
        })
        .count()
}

/// True when the evidence carries a `seg/{name}` slash mention whose owner
/// segment is alphanumeric-ish (`acme/guiwright`, `github.com/d/web`) —
/// the remote `owner/repo` shape (T1). Plain `/repos/name` paths do not
/// count (that is the path signal's evidence).
pub(super) fn has_owner_repo_mention(evidence: &str, name_lower: &str) -> bool {
    let needle = format!("/{name_lower}");
    let bytes = evidence.as_bytes();
    let mut pos = 0;
    while let Some(found) = evidence[pos..].find(&needle) {
        let start = pos + found;
        let end = start + needle.len();
        let right_ok = end == bytes.len()
            || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'_' && bytes[end] != b'-');
        let owner_alnum = start > 0 && bytes[start - 1].is_ascii_alphanumeric();
        if right_ok && owner_alnum {
            return true;
        }
        pos = start + needle.len();
    }
    false
}

/// True when the branch field carries the repository name as a consecutive
/// hyphen-token run inside one path segment (`feature/notes-app-server-auth`
/// contains `notes-app-server`; M58: the reporter's checked-out branch).
/// Branches tokenize on `/` for segments and `-` within a segment, so
/// hyphenated repo names match their own token sequence.
pub(super) fn branch_mentions(branch_lower: &str, name_lower: &str) -> bool {
    let name_tokens: Vec<&str> = name_lower.split('-').collect();
    if name_tokens.iter().any(|token| token.is_empty()) {
        return false;
    }
    branch_lower.split('/').any(|segment| {
        let tokens: Vec<&str> = segment.split('-').collect();
        if tokens.len() < name_tokens.len() {
            return false;
        }
        tokens
            .windows(name_tokens.len())
            .any(|window| window == name_tokens)
    })
}

/// Specificity bonus for a repository name: hyphenated names are the most
/// distinctive, then longer names (H-061 calibration).
pub(super) fn specificity_bonus(name_lower: &str) -> f64 {
    if name_lower.contains('-') {
        0.20
    } else if name_lower.len() >= 7 {
        0.15
    } else if name_lower.len() >= 6 {
        0.10
    } else {
        0.0
    }
}

/// The recency decay for a candidate last active `age_ms` ago: halves every
/// [`RECENCY_HALF_LIFE_HOURS`] hours down to [`RECENCY_FLOOR`] of the bump.
/// Pure integer hour math — no float casts, deterministic everywhere.
pub(super) fn recency_decay(age_ms: u64) -> f64 {
    let mut decay = 1.0;
    let mut hours_left = age_ms / (RECENCY_HALF_LIFE_HOURS * 3_600_000);
    for _ in 0..64 {
        if hours_left == 0 || decay <= RECENCY_FLOOR {
            break;
        }
        decay *= 0.5;
        hours_left = hours_left.saturating_sub(1);
    }
    if decay < RECENCY_FLOOR {
        RECENCY_FLOOR
    } else {
        decay
    }
}
