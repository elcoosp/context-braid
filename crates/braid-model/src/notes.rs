//! The M152 session-notes model (`docs/milestones/M152.md` T1/T2): the
//! user's Markdown annotations on sessions and workspaces, the turn/URL
//! bookmarks and the derived commit/PR link metadata.
//!
//! > **T1.** Markdown notes per session/workspace; bookmarks linking to
//! > conversation URLs and turn markers (metadata only); search.
//! > **T2.** Auto-link to commits and PRs; export with the session.
//!
//! A note is metadata-plus-user-content anchored to exactly one thing — a
//! session id or a workspace (repo) label; the store refuses to guess the
//! anchor. Bookmarks are metadata only (INV-11: a conversation URL or a
//! turn id is stored as an address, never fetched or followed).
//! [`extract_links`] is the T2 auto-linker: a pure, deterministic scanner
//! over the note body that derives commit/PR references as ids — it never
//! resolves, fetches or rewrites the text.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The derived-link cap per note (T2; INV-13: bounded resources). A body
/// stuffed with references derives the first [`MAX_NOTE_LINKS`] and stops —
/// the metadata never grows unbounded with the text.
pub const MAX_NOTE_LINKS: usize = 32;

/// The maximum note-body size the service accepts (T3/INV-13): notes are
/// annotations, not paste bins.
pub const MAX_NOTE_BODY_BYTES: usize = 64 * 1024;

/// What a derived link points at (T2). A string enum — the wire and schema
/// vocabulary stays flat (the M131 `ArtifactKind` shape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoteLinkKind {
    /// A commit sha the note references (T2).
    Commit,
    /// A pull request the note references (T2).
    PullRequest,
}

impl NoteLinkKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::PullRequest => "pull_request",
        }
    }

    /// Parses a wire name back into the kind; `None` for an unknown name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "commit" => Some(Self::Commit),
            "pull_request" => Some(Self::PullRequest),
            _ => None,
        }
    }
}

/// One derived link (T2): metadata ids only — the note text is never
/// rewritten and the reference is never resolved or fetched (INV-11).
/// The flat option shape keeps the schema projection plain (the
/// `ArtifactSource` shape, not a tagged enum).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoteLink {
    /// What the reference points at (`commit` | `pull_request`).
    pub kind: NoteLinkKind,
    /// The commit sha (`kind: commit`), abbreviated or full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    /// The `owner/repo` label for a PR reference (`None` = same-repo `#n`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The PR number (`kind: pull_request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

/// What a bookmark addresses (T1). Metadata only — a conversation URL or a
/// turn id is an address the UI can jump to, never content (INV-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BookmarkKind {
    /// A link to the conversation itself (the agent tab's URL).
    ConversationUrl,
    /// A marker pinned to one turn of the conversation (the M40/M95 turn
    /// id).
    TurnMarker,
}

impl BookmarkKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConversationUrl => "conversation_url",
            Self::TurnMarker => "turn_marker",
        }
    }

    /// Parses a wire name back into the kind; `None` for an unknown name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "conversation_url" => Some(Self::ConversationUrl),
            "turn_marker" => Some(Self::TurnMarker),
            _ => None,
        }
    }
}

/// One session note (T1): the user's Markdown annotation anchored to a
/// session or a workspace, with the derived link metadata (T2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionNote {
    /// The stable note id (`note-<12 hex>` — server-composed on first
    /// save, supplied on edit).
    pub id: String,
    /// The anchored session id (`None` for a workspace note).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The anchored workspace label (`None` for a session note).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The Markdown body (the user's content — T3: stays local).
    pub body: String,
    /// The derived commit/PR metadata (T2 auto-link; ids only).
    pub links: Vec<NoteLink>,
    /// When the note was created (epoch ms; edits keep the stamp).
    pub created_ms: u64,
    /// When the note last changed (epoch ms).
    pub updated_ms: u64,
}

/// One session bookmark (T1): a metadata-only address (conversation URL or
/// turn marker) the user pinned for quick return.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBookmark {
    /// The stable bookmark id (`bm-<8 hex>` of `(session, kind, target)`).
    pub id: String,
    /// The session the bookmark belongs to (T1: bookmarks are
    /// session-scoped).
    pub session_id: String,
    /// What the bookmark addresses (T1).
    pub kind: BookmarkKind,
    /// The addressed conversation URL or turn id (metadata only, INV-11).
    pub target: String,
    /// The optional user label rendered by the surfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// When the bookmark was first recorded (epoch ms).
    pub created_ms: u64,
    /// When the bookmark last changed (epoch ms).
    pub updated_ms: u64,
}

/// Whether `token` is a plausible commit sha: 7–40 hex characters. The
/// abbreviated-sha floor is git's default short length; the ceiling is the
/// full sha-1. Purely lexical — the reference is never resolved (INV-11).
fn looks_like_commit_sha(token: &str) -> bool {
    (7..=40).contains(&token.len()) && token.chars().all(|c| c.is_ascii_hexdigit())
}

/// The per-token PR patterns (T2): `#n` (same-repo), `owner/repo#n` and
/// the GitHub `…/pull/n` URL. Returns the parsed link, if any.
fn parse_pr_reference(token: &str) -> Option<NoteLink> {
    // Shorthand `owner/repo#n` (before the bare `#n` check — the same
    // prefix would otherwise parse as a same-repo reference).
    if let Some((repo, number)) = token.split_once('#')
        && repo.contains('/')
        && !repo.is_empty()
        && let Ok(number) = number.parse::<u64>()
    {
        return Some(NoteLink {
            kind: NoteLinkKind::PullRequest,
            sha: None,
            repo: Some(repo.to_string()),
            number: Some(number),
        });
    }
    // Bare same-repo `#n`.
    if let Some(number) = token.strip_prefix('#')
        && let Ok(number) = number.parse::<u64>()
    {
        return Some(NoteLink {
            kind: NoteLinkKind::PullRequest,
            sha: None,
            repo: None,
            number: Some(number),
        });
    }
    // The GitHub PR URL: `https://github.com/owner/repo/pull/42`.
    if let Some(rest) = token
        .strip_prefix("https://github.com/")
        .or_else(|| token.strip_prefix("http://github.com/"))
        && let Some((repo, tail)) = rest.split_once("/pull/")
    {
        let number = tail
            .split(['#', '/', '?'])
            .next()
            .and_then(|digits| digits.parse::<u64>().ok());
        if let Some(number) = number {
            return Some(NoteLink {
                kind: NoteLinkKind::PullRequest,
                sha: None,
                repo: Some(repo.to_string()),
                number: Some(number),
            });
        }
    }
    None
}

/// Splits `body` into whitespace tokens with the surrounding punctuation
/// trimmed, so `(#42)` and `"abc1234,"` still parse (T2).
fn tokens(body: &str) -> impl Iterator<Item = &str> {
    body.split_whitespace().map(|token| {
        token.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | '`' | ',' | '.' | ';' | ':'
            )
        })
    })
}

/// Derives the commit/PR link metadata from a note body (T2
/// "auto-link to commits and PRs"). Deterministic, order-preserving
/// (first occurrence wins), de-duplicated and capped at
/// [`MAX_NOTE_LINKS`] (INV-13). The scanner is lexical: a hex word that is
/// not a sha is possible, and the reference is metadata the UI renders —
/// never something the daemon resolves or rewrites (INV-11).
#[must_use]
pub fn extract_links(body: &str) -> Vec<NoteLink> {
    let mut links: Vec<NoteLink> = Vec::new();
    for token in tokens(body) {
        if links.len() >= MAX_NOTE_LINKS {
            break;
        }
        if looks_like_commit_sha(token) {
            let link = NoteLink {
                kind: NoteLinkKind::Commit,
                sha: Some(token.to_ascii_lowercase()),
                repo: None,
                number: None,
            };
            if !links.contains(&link) {
                links.push(link);
            }
            continue;
        }
        if let Some(link) = parse_pr_reference(token)
            && !links.contains(&link)
        {
            links.push(link);
        }
    }
    links
}

/// Composes the stable note id: `note-` + 12 hex of the SHA-256 over the
/// anchor and body (bounded, harmless — the `compose_artifact_id`
/// discipline). The id is derived at first save; edits keep the caller's
/// id.
#[must_use]
pub fn compose_note_id(session_id: Option<&str>, repo: Option<&str>, body: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(session_id.unwrap_or("-"));
    hasher.update(b"|");
    hasher.update(repo.unwrap_or("-"));
    hasher.update(b"|");
    hasher.update(body.as_bytes());
    let digest = hasher.finalize();
    let mut short = String::with_capacity(12);
    for byte in digest.iter().take(6) {
        use std::fmt::Write as _;
        write!(short, "{byte:02x}").ok();
    }
    format!("note-{short}")
}

/// Composes the stable bookmark id: `bm-` + 8 hex of the SHA-256 over
/// `(session, kind, target)` — the same triple the store's primary key
/// uses, so re-bookmarking composes the same id (INV-14).
#[must_use]
pub fn compose_bookmark_id(session_id: &str, kind: &str, target: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(session_id.as_bytes());
    hasher.update(b"|");
    hasher.update(kind.as_bytes());
    hasher.update(b"|");
    hasher.update(target.as_bytes());
    let digest = hasher.finalize();
    let mut short = String::with_capacity(8);
    for byte in digest.iter().take(4) {
        use std::fmt::Write as _;
        write!(short, "{byte:02x}").ok();
    }
    format!("bm-{short}")
}

#[cfg(test)]
mod tests {
    use super::{
        BookmarkKind, MAX_NOTE_LINKS, NoteLink, NoteLinkKind, compose_bookmark_id, compose_note_id,
        extract_links,
    };

    #[test]
    fn t2_extract_derives_commits_and_prs() {
        let links = extract_links(
            "landed in abc1234 and review https://github.com/elcoosp/context-braid/pull/42",
        );
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, NoteLinkKind::Commit);
        assert_eq!(links[0].sha.as_deref(), Some("abc1234"));
        assert_eq!(links[1].kind, NoteLinkKind::PullRequest);
        assert_eq!(links[1].repo.as_deref(), Some("elcoosp/context-braid"));
        assert_eq!(links[1].number, Some(42));
    }

    #[test]
    fn t2_shorthands_and_bare_references_parse() {
        let links = extract_links("elcoosp/context-braid#7 and the bare #9 plus (#42)");
        let mut numbers: Vec<(Option<&str>, u64)> = links
            .iter()
            .map(|link| (link.repo.as_deref(), link.number.unwrap_or(0)))
            .collect();
        numbers.sort_by_key(|(_, number)| *number);
        assert_eq!(
            numbers,
            vec![(Some("elcoosp/context-braid"), 7), (None, 9), (None, 42)],
            "the owner/repo#n, bare #n and punctuated forms all parse"
        );
    }

    #[test]
    fn t2_links_dedup_and_cap() {
        let body = format!("{} repeat", "abc1234 ".repeat(MAX_NOTE_LINKS + 8));
        let links = extract_links(&body);
        assert_eq!(links.len(), 1, "identical references dedup");
        let many: Vec<NoteLink> = extract_links(&format!(
            "{} tail",
            (0..MAX_NOTE_LINKS + 8)
                .map(|n| format!("{n:07x} "))
                .collect::<String>()
        ));
        assert_eq!(many.len(), MAX_NOTE_LINKS, "the derived cap holds");
    }

    #[test]
    fn t2_non_references_stay_untouched() {
        assert!(extract_links("no references here, just prose").is_empty());
        assert!(
            extract_links("# heading one").is_empty(),
            "a heading is not a PR"
        );
        assert!(extract_links("hello world").is_empty());
    }

    #[test]
    fn t1_bookmark_kind_vocabulary_round_trips() {
        for kind in [BookmarkKind::ConversationUrl, BookmarkKind::TurnMarker] {
            assert_eq!(BookmarkKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(BookmarkKind::parse("other"), None);
    }

    #[test]
    fn ids_are_stable_and_bounded() {
        let note = compose_note_id(Some("s1"), None, "body");
        assert_eq!(note, compose_note_id(Some("s1"), None, "body"));
        assert!(note.starts_with("note-") && note.len() <= 32);
        assert_ne!(
            compose_note_id(Some("s1"), None, "a"),
            compose_note_id(Some("s2"), None, "a"),
            "the anchor is part of the identity"
        );
        let bm = compose_bookmark_id("s1", "conversation_url", "https://x");
        assert_eq!(
            bm,
            compose_bookmark_id("s1", "conversation_url", "https://x"),
            "INV-14: the same triple composes the same id"
        );
        assert!(bm.starts_with("bm-") && bm.len() <= 32);
    }
}
