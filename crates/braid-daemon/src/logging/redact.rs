//! The M15 T2 redaction layer's core: deterministic, dependency-free
//! rewriting of sensitive values so a default-mode log line never carries a
//! full URL query string or prompt text (M15 A1, tested with a corpus).
//!
//! Contract (M15 T2, `docs/milestones/M15.md`):
//! - URLs become `{scheme}://{host}#u{hash8(path?query)}` — the host stays
//!   readable so an operator can tell *which* site, the path+query become a
//!   stable short hash so a session stays correlatable without leaking.
//! - Sensitive *fields* (`title`, `raw_title`, `tab_title`, `prompt`,
//!   `url`, `uri`, `href`) are hashed, never truncated in plaintext — a
//!   truncation would leak the first characters of the very content A1
//!   forbids. Non-sensitive string values longer than 256 chars are
//!   truncated with a length marker (log hygiene, bounded lines).
//! - `debug_unsafe` (the `--debug-unsafe` flag) restores raw values — an
//!   explicit, visible bypass.

/// Fields whose values are prompt- or title-like and always hashed in
/// default mode.
const SENSITIVE_FIELDS: [&str; 7] = [
    "title",
    "raw_title",
    "tab_title",
    "prompt",
    "url",
    "uri",
    "href",
];

/// The maximum length of a non-sensitive string value before it is
/// truncated with a `(len=N)` marker.
const MAX_PLAIN_VALUE_LEN: usize = 256;

/// FNV-1a 32-bit rendered as 8 hex characters — tiny, stable across runs,
/// no dependency; short enough for log lines, long enough to avoid
/// accidental collisions in a single daemon's lifetime.
#[must_use]
pub fn hash8(input: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in input.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Whether `name` is a field the redactor always treats as sensitive.
#[must_use]
pub fn is_sensitive_field(name: &str) -> bool {
    SENSITIVE_FIELDS.contains(&name)
}

/// The M15 redactor: `enabled` is the `[logs].redact` switch, `debug_unsafe`
/// the persisted/CLI bypass. When `enabled` is false nothing is rewritten
/// (the operator turned redaction off deliberately).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Redactor {
    pub enabled: bool,
    pub debug_unsafe: bool,
}

impl Redactor {
    /// The redactor for a [`crate::logging::LogSettings`] snapshot.
    #[must_use]
    pub const fn new(enabled: bool, debug_unsafe: bool) -> Self {
        Self {
            enabled,
            debug_unsafe,
        }
    }

    /// The raw output flag: either redaction is off or the unsafe bypass is
    /// explicitly requested.
    #[must_use]
    pub const fn passthrough(self) -> bool {
        !self.enabled || self.debug_unsafe
    }

    /// Redacts any embedded `http(s)://` URL inside free text (message
    /// bodies included): query strings and paths are replaced by a hash.
    #[must_use]
    pub fn redact_str(&self, value: &str) -> String {
        if self.passthrough() {
            return value.to_string();
        }
        let mut out = String::with_capacity(value.len());
        let mut rest = value;
        while let Some(at) = find_url(rest) {
            out.push_str(&rest[..at]);
            let (redacted, consumed) = redact_url(&rest[at..]);
            out.push_str(&redacted);
            rest = &rest[(at + consumed)..];
        }
        out.push_str(rest);
        out
    }

    /// Redacts one recorded field. Sensitive names are hashed; every other
    /// value only gets URL-scanned and length-truncated.
    #[must_use]
    pub fn redact_field(&self, name: &str, value: &str) -> String {
        if self.passthrough() {
            return value.to_string();
        }
        if is_sensitive_field(name) {
            // URL-shaped fields keep their host (an operator must be able to
            // tell which site) and hash the path+query; title/prompt-like
            // fields are hashed whole — a truncation would leak the first
            // characters of exactly the content A1 forbids.
            if matches!(name, "url" | "uri" | "href") {
                return self.redact_str(value);
            }
            return format!("#h{}(len={})", hash8(value), value.chars().count());
        }
        let scanned = self.redact_str(value);
        truncate_plain(&scanned)
    }
}

/// Truncates a non-sensitive value beyond the plain-value budget.
fn truncate_plain(value: &str) -> String {
    if value.chars().count() <= MAX_PLAIN_VALUE_LEN {
        return value.to_string();
    }
    let cut: String = value.chars().take(MAX_PLAIN_VALUE_LEN).collect();
    let total = value.chars().count();
    format!("{cut}…(len={total})")
}

/// Finds the byte offset of the next `http://` or `https://` URL start.
fn find_url(rest: &str) -> Option<usize> {
    let http = rest.find("http://");
    let https = rest.find("https://");
    match (http, https) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Rewrites one URL (starting at `scheme://`) into `scheme://host#u{hash}`.
/// Returns the rewritten form and the number of bytes consumed.
fn redact_url(url: &str) -> (String, usize) {
    let after_scheme = url.find("://").map_or(0, |at| at + 3);
    // The URL ends at the first character that cannot belong to it.
    let end = url[after_scheme..]
        .find(|c: char| {
            c.is_whitespace()
                || c == '"'
                || c == '\''
                || c == ')'
                || c == '<'
                || c == '>'
                || c == '`'
        })
        .map_or(url.len(), |at| after_scheme + at);
    let whole = &url[..end];
    let authority_end = whole[after_scheme..]
        .find(['/', '?', '#'])
        .map_or(whole.len(), |at| after_scheme + at);
    // The authority excludes the scheme: `https://host` — writing the scheme
    // again would double it (`https://https://host`, caught by the demo).
    let host = &whole[after_scheme..authority_end];
    let secret_part = &whole[after_scheme..]; // path + query + fragment
    let scheme = whole[..after_scheme - 3].to_string();
    let redacted = format!("{scheme}://{host}#u{}", hash8(secret_part));
    (redacted, end)
}

#[cfg(test)]
mod tests {
    use super::{Redactor, is_sensitive_field};

    #[test]
    fn urls_lose_query_and_path_but_keep_host() {
        let redactor = Redactor::new(true, false);
        let out =
            redactor.redact_str("opened https://docs.example.com/search?q=secret&token=abc in tab");
        assert!(!out.contains("q=secret"), "{out}");
        assert!(!out.contains('?'), "{out}");
        assert!(out.contains("https://docs.example.com#u"), "{out}");
        let stable =
            redactor.redact_str("opened https://docs.example.com/search?q=secret&token=abc in tab");
        assert_eq!(out, stable, "same URL redacts identically (correlation)");
        assert_eq!(
            out.matches('#').count(),
            out.matches("#u").count(),
            "host hash once"
        );
        assert!(
            !out.contains("https://https"),
            "scheme must not be doubled: {out}"
        );
        assert!(
            out.contains("https://docs.example.com#u"),
            "scheme://host#hash shape: {out}"
        );
    }

    #[test]
    fn multiple_urls_in_one_message_are_all_rewritten() {
        let redactor = Redactor::new(true, false);
        let out =
            redactor.redact_str("https://a.example.com/x?y=1 then http://b.example.org/p?z=2 done");
        assert!(!out.contains("y=1") && !out.contains("z=2"), "{out}");
        assert!(
            out.contains("a.example.com") && out.contains("b.example.org"),
            "{out}"
        );
    }

    #[test]
    fn sensitive_fields_are_hashed_not_truncated() {
        let redactor = Redactor::new(true, false);
        let out =
            redactor.redact_field("title", "Review my secret refactoring prompt about payroll");
        assert!(!out.contains("Review"), "no plaintext leak: {out}");
        assert!(out.starts_with("#h") && out.contains("(len=49)"), "{out}");
        let same =
            redactor.redact_field("title", "Review my secret refactoring prompt about payroll");
        assert_eq!(out, same);
        assert!(is_sensitive_field("prompt") && is_sensitive_field("raw_title"));
        assert!(!is_sensitive_field("payload"));
    }

    #[test]
    fn plain_fields_get_url_scan_and_length_hygiene_only() {
        let redactor = Redactor::new(true, false);
        let payload = "x".repeat(300);
        let out = redactor.redact_field("payload", &payload);
        assert!(out.len() < 320, "long plain values truncate: {}", out.len());
        assert!(out.contains("(len=300)"), "{out}");
        let with_url = redactor.redact_field("payload", "see https://h.example.com/a?b=c");
        assert!(!with_url.contains("b=c"), "{with_url}");
    }

    #[test]
    fn disabled_or_debug_unsafe_restores_everything() {
        let redactor = Redactor::new(false, false);
        assert_eq!(
            redactor.redact_str("https://a.example.com/x?token=abc"),
            "https://a.example.com/x?token=abc"
        );
        let redactor = Redactor::new(true, true);
        assert_eq!(
            redactor.redact_field("title", "secret prompt"),
            "secret prompt"
        );
    }
}
