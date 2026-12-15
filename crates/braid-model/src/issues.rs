//! The M80 issue-key parser (`docs/milestones/M80.md` T1): the pure,
//! offline half of issue and ticket linking — keys are extracted from
//! branch/PR/commit text, the title/state fetch lives in `braid-git`
//! (`issue_connectors.rs` and the `Forge::issue` verb).
//!
//! > **T1.** Parse issue keys from branch/PR/commit messages (GitHub
//! > `#123`, Linear `ABC-123`, Jira keys) with configurable patterns.
//! > **A2.** Connectors are optional and off by default.
//!
//! Recognized shapes (word-bounded, INV-13-bounded yield):
//! - GitHub shorthand `#123` — `#` + at most 6 digits (the tracker-key
//!   digit cap applies to both shapes), not glued to a larger token.
//! - Tracker keys `ABC-123` — an uppercase alnum prefix (`A-Z0-9`, at
//!   least one letter, 2–10 chars) + `-` + digits. Short prefixes (≤ 3
//!   chars) classify as Linear-style, longer ones as Jira-style; the two
//!   shapes are otherwise identical.
//! - User-configured prefixes (`[issue_links].custom_prefixes`) match
//!   case-insensitively and classify as [`IssueSystem::Custom`].
//!
//! Everything here is pure data — no network, no clock (INV-11: untrusted
//! text is data, never instructions).

use serde::{Deserialize, Serialize};

/// The INV-13 yield cap: at most this many keys per text, first-seen wins.
/// A commit message flooding keys cannot grow the payload unbounded.
pub const MAX_KEYS_PER_TEXT: usize = 8;

/// The tracker family a parsed key belongs to (M80 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueSystem {
    /// GitHub shorthand `#123`.
    GitHub,
    /// Linear-style short prefix (`ABC-123`, prefix ≤ 3 chars).
    Linear,
    /// Jira-style project key (`PROJ-7`, prefix ≥ 4 chars).
    Jira,
    /// A user-configured prefix (`[issue_links].custom_prefixes`).
    Custom,
}

impl IssueSystem {
    /// The payload/connector vocabulary (lowercase).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Linear => "linear",
            Self::Jira => "jira",
            Self::Custom => "custom",
        }
    }
}

/// One parsed issue reference: the tracker family plus the normalized key
/// (`ABC-123`, `#123` — uppercase, no surrounding noise).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueKey {
    pub system: IssueSystem,
    pub key: String,
}

/// One optional tracker connector's endpoint (M80 T2: "optional
/// Linear/Jira connectors with user tokens"). Absent (the default) means
/// the connector is not configured — nothing is constructed, nothing
/// dials out (A2). The token rides the user's private config file; it is
/// never logged and never leaves the machine except to its own endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorConfig {
    /// The API root (`https://api.linear.app`,
    /// `https://acme.atlassian.net`).
    #[serde(default)]
    pub base: String,
    /// The user's API token (data, never executed — INV-11).
    #[serde(default)]
    pub token: String,
}

impl ConnectorConfig {
    /// Whether the connector is actually configured (both halves present).
    #[must_use]
    pub fn is_configured(&self) -> bool {
        !self.base.trim().is_empty() && !self.token.trim().is_empty()
    }
}

/// The M80 configuration (`[issue_links]` in v2 config, M80 T1 "with
/// configurable patterns" + A2 "connectors are optional and off by
/// default"). `enabled` gates every *fetch* (the forge issue verb and the
/// Linear/Jira connectors); key *parsing* is local-only and always
/// available to the matcher.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueLinkConfig {
    /// When `false` (the default), no issue title/state is ever fetched.
    #[serde(default)]
    pub enabled: bool,
    /// Extra key prefixes recognized alongside the built-in shapes
    /// (`ops-42` with `"ops"` configured); matched case-insensitively.
    #[serde(default)]
    pub custom_prefixes: Vec<String>,
    /// The optional Linear connector (M80 T2); off while `None`.
    #[serde(default)]
    pub linear: Option<ConnectorConfig>,
    /// The optional Jira connector (M80 T2); off while `None`.
    #[serde(default)]
    pub jira: Option<ConnectorConfig>,
}

impl IssueLinkConfig {
    /// The parser's per-text yield cap (INV-13), reachable at the type path.
    pub const MAX_KEYS_PER_TEXT: usize = MAX_KEYS_PER_TEXT;
}

/// The prefix of a tracker key: `ABC-123` → `ABC`, `#123` → none.
#[must_use]
pub fn key_prefix(key: &IssueKey) -> Option<String> {
    match key.system {
        IssueSystem::GitHub => None,
        _ => key.key.split('-').next().map(String::from),
    }
}

/// Parses the issue keys in `text` (branch name, PR title, commit message,
/// any untrusted text) under `cfg`. First-seen order, deduplicated, capped
/// at [`MAX_KEYS_PER_TEXT`] (INV-13). Total on hostile input.
#[must_use]
pub fn parse_issue_keys(text: &str, cfg: &IssueLinkConfig) -> Vec<IssueKey> {
    let mut keys: Vec<IssueKey> = Vec::new();
    let push = |keys: &mut Vec<IssueKey>, key: IssueKey| {
        if keys.len() >= MAX_KEYS_PER_TEXT {
            return;
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    let bytes = text.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let is_wordish = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        // GitHub shorthand `#123`: word-bounded on the left (a preceding
        // `#` is not a boundary either — `##12` is noise, not a key), and
        // the digit run ends before another digit-glued token.
        if byte == b'#' && (index == 0 || (!is_word(bytes[index - 1]) && bytes[index - 1] != b'#'))
        {
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() && cursor - index <= 6 {
                cursor += 1;
            }
            let digits = cursor > index + 1;
            let right_ok = cursor == bytes.len() || !is_word(bytes[cursor]);
            if digits && right_ok {
                push(
                    &mut keys,
                    IssueKey {
                        system: IssueSystem::GitHub,
                        key: text[index..cursor].to_string(),
                    },
                );
                index = cursor;
                continue;
            }
        }
        // Word-shaped tokens: try the `PREFIX-123` tracker shapes at word
        // starts only (never inside a larger token).
        if byte.is_ascii_alphanumeric()
            && (index == 0 || !is_wordish(bytes[index - 1]))
            && let Some((key, end)) = parse_tracker_key(text, index, cfg)
        {
            push(&mut keys, key);
            index = end;
            continue;
        }
        index += 1;
    }
    keys
}

/// Tries to parse a `PREFIX-123` tracker key starting at `start` (which
/// must be a word start). Returns the key and the end offset.
fn parse_tracker_key(text: &str, start: usize, cfg: &IssueLinkConfig) -> Option<(IssueKey, usize)> {
    let bytes = text.as_bytes();
    // The word run before the `-`.
    let mut cursor = start;
    while cursor < bytes.len() && bytes[cursor].is_ascii_alphanumeric() {
        cursor += 1;
    }
    if cursor == start || cursor >= bytes.len() || bytes[cursor] != b'-' {
        return None;
    }
    let word = &text[start..cursor];
    // The digit run after the `-` (1..=6 digits).
    let digits_start = cursor + 1;
    let mut digits_end = digits_start;
    while digits_end < bytes.len()
        && bytes[digits_end].is_ascii_digit()
        && digits_end - digits_start < 6
    {
        digits_end += 1;
    }
    if digits_end == digits_start {
        return None;
    }
    // Word-bounded on the right: a digit tail (`1234` in `1234beef`) or an
    // alphanumeric tail rejects the token; end-of-text is a valid boundary.
    if digits_end < bytes.len() && bytes[digits_end].is_ascii_alphanumeric() {
        return None;
    }
    let digits = &text[digits_start..digits_end];
    // Configured custom prefixes match case-insensitively and win first.
    if cfg
        .custom_prefixes
        .iter()
        .any(|prefix| prefix.trim().eq_ignore_ascii_case(word))
    {
        return Some((
            IssueKey {
                system: IssueSystem::Custom,
                key: format!("{}-{digits}", word.to_uppercase()),
            },
            digits_end,
        ));
    }
    // Built-in tracker shape: uppercase alnum with at least one letter,
    // 2–10 chars. Prefix length classifies the family (Linear keys are
    // short codes; Jira project keys run longer).
    let is_upper_shape = word.len() >= 2
        && word.len() <= 10
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_uppercase());
    if is_upper_shape {
        let system = if word.len() <= 3 {
            IssueSystem::Linear
        } else {
            IssueSystem::Jira
        };
        return Some((
            IssueKey {
                system,
                key: format!("{word}-{digits}"),
            },
            digits_end,
        ));
    }
    None
}

/// The uppercase project prefixes of the parsed keys — the matching
/// signal's input (M80 T3: "Use issues as matching signals (M69)").
/// First-seen order, deduplicated, capped like the keys.
#[must_use]
pub fn issue_key_prefixes(text: &str, cfg: &IssueLinkConfig) -> Vec<String> {
    let mut prefixes: Vec<String> = Vec::new();
    for key in parse_issue_keys(text, cfg) {
        if let Some(prefix) = key_prefix(&key)
            && !prefixes.contains(&prefix)
            && prefixes.len() < MAX_KEYS_PER_TEXT
        {
            prefixes.push(prefix);
        }
    }
    prefixes
}

#[cfg(test)]
mod tests {
    use super::{IssueLinkConfig, parse_issue_keys};

    /// Word boundaries: keys glued into larger tokens never parse.
    #[test]
    fn word_boundaries_hold() {
        let cfg = IssueLinkConfig::default();
        assert_eq!(parse_issue_keys("xABC-12", &cfg), Vec::new());
        assert_eq!(parse_issue_keys("ABC-12y", &cfg), Vec::new());
        assert_eq!(parse_issue_keys("a#12", &cfg), Vec::new());
        assert_eq!(parse_issue_keys("##12", &cfg), Vec::new());
    }
}
