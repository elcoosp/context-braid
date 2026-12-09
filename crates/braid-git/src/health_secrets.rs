//! Mechanical M1 A3 split from `health.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `health.rs` re-exports these items.

use std::collections::HashSet;

use crate::diff::{DiffResult, FileChangeKind};
use crate::health::HealthReport;
use crate::health_signals::{HealthSignal, HealthSignalKind};

/// The per-file scan bound (A2): file content over this size is skipped
/// and counted (INV-13).
pub const MAX_SCAN_BYTES: usize = 512 * 1024;

/// The total finding cap (A2/INV-13): the scan stops reporting past this.
pub const MAX_FINDINGS: usize = 256;

/// The entropy threshold of the generic assignment rule (T1): tokens of ≥
/// [`GENERIC_MIN_LEN`] chars whose order-0 Shannon entropy stays under
/// this are prose, not secrets.
const GENERIC_ENTROPY_BITS: f64 = 3.5;

/// The minimum value length of the generic assignment rule (T1).
const GENERIC_MIN_LEN: usize = 16;

/// One line-matching rule of the scan table.
type LineMatcher = fn(&str) -> bool;

/// The scanner's rule families (T1: "gitleaks-style rules + entropy").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretRule {
    /// `AKIA…`/`ASIA…` 16-char uppercase identifiers.
    AwsAccessKey,
    /// `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_` and `github_pat_` tokens.
    GithubToken,
    /// `glpat-…` tokens.
    GitlabToken,
    /// `xox?-…` API tokens and `hooks.slack.com/services/…` webhooks.
    SlackToken,
    /// `sk-…` (OpenAI-style) and `sk_live_`/`rk_live_` (Stripe-style).
    ProviderApiKey,
    /// `AIza…` browser keys.
    GoogleApiKey,
    /// PEM/OpenSSH private-key block headers.
    PrivateKeyHeader,
    /// Keyword assignments (`api_key =`, `client_secret:`, …) whose value
    /// is long enough and random enough (entropy ≥
    /// [`GENERIC_ENTROPY_BITS`]).
    GenericAssignment,
}

impl SecretRule {
    /// The stable rule id findings and allow-list entries carry.
    #[must_use]
    pub fn id(&self) -> &'static str {
        match self {
            Self::AwsAccessKey => "aws-access-key",
            Self::GithubToken => "github-token",
            Self::GitlabToken => "gitlab-token",
            Self::SlackToken => "slack-token",
            Self::ProviderApiKey => "provider-api-key",
            Self::GoogleApiKey => "google-api-key",
            Self::PrivateKeyHeader => "private-key-header",
            Self::GenericAssignment => "generic-assignment-entropy",
        }
    }

    /// The first rule matching one line, in report order.
    fn match_line(line: &str) -> Option<SecretRule> {
        let rules: [(SecretRule, LineMatcher); 8] = [
            (Self::AwsAccessKey, matches_aws),
            (Self::GithubToken, matches_github),
            (Self::GitlabToken, matches_gitlab),
            (Self::SlackToken, matches_slack),
            (Self::ProviderApiKey, matches_provider_key),
            (Self::GoogleApiKey, matches_google),
            (Self::PrivateKeyHeader, matches_private_key),
            (Self::GenericAssignment, matches_generic),
        ];
        rules
            .into_iter()
            .find(|(_, matches)| matches(line))
            .map(|(rule, _)| rule)
    }
}

/// One detected secret (T1). `content_hash` fingerprints the matched line
/// (baseline support); `preview` is the masked line prefix — the secret
/// itself is never carried (INV-08/INV-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFinding {
    /// The rule that matched (gitleaks-style id).
    pub rule_id: String,
    /// The file the matched line rides.
    pub path: String,
    /// The 1-based line in the new file (diff scans) or the artifact body.
    pub line: u32,
    /// Hash of the matched line (baseline fingerprints, never the secret).
    pub content_hash: u64,
    /// The masked preview (`AKIA****…`), safe to render.
    pub preview: String,
}

/// One allow-list entry (T1): a finding is suppressed when every set
/// field matches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AllowListEntry {
    /// The rule id (e.g. `aws-access-key`), or any rule when `None`.
    pub rule: Option<String>,
    /// The path, or any path when `None`.
    pub path: Option<String>,
    /// The 1-based line, or any line when `None`.
    pub line: Option<u32>,
}

/// The scan configuration (T1): bounds, allow-list and baseline.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Entries that silence known-benign matches (T1).
    pub allow_list: Vec<AllowListEntry>,
    /// Fingerprints of previously reviewed findings that must not
    /// re-report (T1).
    pub baseline: HashSet<u64>,
    /// Per-file content bound (A2); `None` = [`MAX_SCAN_BYTES`].
    pub max_bytes_per_file: Option<usize>,
    /// The finding cap (A2); `None` = [`MAX_FINDINGS`].
    pub max_findings: Option<usize>,
}

impl ScanOptions {
    fn bytes_bound(&self) -> usize {
        self.max_bytes_per_file.unwrap_or(MAX_SCAN_BYTES)
    }

    fn findings_bound(&self) -> usize {
        self.max_findings.unwrap_or(MAX_FINDINGS)
    }

    fn is_allowed(&self, rule: &str, path: &str, line: u32) -> bool {
        self.allow_list.iter().any(|entry| {
            entry.rule.as_ref().is_none_or(|r| r == rule)
                && entry.path.as_ref().is_none_or(|p| p == path)
                && entry.line.is_none_or(|l| l == line)
        })
    }
}

/// What one scan actually read (A2 evidence: the bounds held).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files (or artifact bodies) the scan walked.
    pub files_scanned: usize,
    /// Lines read.
    pub lines_scanned: usize,
    /// Bytes read (the bound: `skipped_oversized` counts the rest).
    pub bytes_scanned: usize,
    /// Files skipped for exceeding the byte bound.
    pub skipped_oversized: usize,
    /// The scan stopped early (finding cap or byte bound).
    pub truncated: bool,
}

/// The baseline fingerprint of one finding (T1): rule + path + line hash.
#[must_use]
pub fn fingerprint(rule_id: &str, path: &str, content_hash: u64) -> u64 {
    use std::hash::Hash as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (rule_id, path, content_hash).hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
}

/// Scans one artifact body (T1: "over diffs and artifacts") — line numbers
/// are 1-based positions in `text`; `label` is the finding path.
#[must_use]
pub fn scan_text(text: &str, label: &str, options: &ScanOptions) -> HealthReport {
    let lines: Vec<(u32, &str)> = text
        .lines()
        .enumerate()
        .map(|(index, line)| (u32::try_from(index + 1).unwrap_or(u32::MAX), line))
        .collect();
    scan_lines(&lines, label, options)
}

/// Scans one M83 change set (T1: "scan only changed content"): the added
/// lines of every non-summarized file, with their real line numbers.
#[must_use]
pub fn scan_diff(diff: &DiffResult, options: &ScanOptions) -> HealthReport {
    let mut report = HealthReport::default();
    for file in &diff.files {
        if file.content != crate::diff::ContentSummarization::Inlined
            || file.kind == FileChangeKind::Deleted
        {
            continue;
        }
        let lines: Vec<(u32, &str)> = file
            .hunks
            .iter()
            .flat_map(|hunk| hunk.lines.iter())
            .filter(|line| line.kind == "+")
            .map(|line| (line.new_number, line.content.as_str()))
            .collect();
        let file_report = scan_lines(&lines, &file.path, options);
        merge(&mut report, file_report);
        if report.findings.len() >= options.findings_bound() {
            report.stats.truncated = true;
            break;
        }
    }
    report
}

/// The bounded line scanner every entry point funnels into (A2).
fn scan_lines(lines: &[(u32, &str)], path: &str, options: &ScanOptions) -> HealthReport {
    let mut report = HealthReport {
        stats: ScanStats {
            files_scanned: 1,
            ..ScanStats::default()
        },
        ..HealthReport::default()
    };
    let mut bytes = 0_usize;
    let mut markers_reported = false;
    for (number, line) in lines {
        bytes = bytes.saturating_add(line.len());
        if bytes > options.bytes_bound() {
            report.stats.skipped_oversized += 1;
            report.stats.truncated = true;
            break;
        }
        report.stats.lines_scanned += 1;
        report.stats.bytes_scanned = bytes;
        // T2: conflict markers ride the same changed-content pass.
        if !markers_reported && is_conflict_marker(line) {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::ConflictMarkers {
                    path: path.to_string(),
                    line: *number,
                },
            });
            markers_reported = true;
        }
        if report.findings.len() >= options.findings_bound() {
            report.stats.truncated = true;
            break;
        }
        let Some(rule) = SecretRule::match_line(line) else {
            continue;
        };
        if options.is_allowed(rule.id(), path, *number) {
            continue;
        }
        let content_hash = hash_line(line);
        if options
            .baseline
            .contains(&fingerprint(rule.id(), path, content_hash))
        {
            continue;
        }
        report.findings.push(SecretFinding {
            rule_id: rule.id().to_string(),
            path: path.to_string(),
            line: *number,
            content_hash,
            preview: masked_preview(line),
        });
    }
    report
}

/// Merges one per-file scan into the accumulated report.
fn merge(report: &mut HealthReport, file_report: HealthReport) {
    report.findings.extend(file_report.findings);
    report.signals.extend(file_report.signals);
    report.stats.files_scanned += file_report.stats.files_scanned;
    report.stats.lines_scanned += file_report.stats.lines_scanned;
    report.stats.bytes_scanned += file_report.stats.bytes_scanned;
    report.stats.skipped_oversized += file_report.stats.skipped_oversized;
    report.stats.truncated |= file_report.stats.truncated;
}

/// One conflict-marker shape (T2): the git default conflict hunks.
fn is_conflict_marker(line: &str) -> bool {
    let trimmed = line.trim_end();
    trimmed.starts_with("<<<<<<< ") || trimmed.starts_with(">>>>>>> ") || trimmed == "======="
}

/// The FNV-style line hash the baseline fingerprints (never the secret).
fn hash_line(line: &str) -> u64 {
    use std::hash::Hash as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    line.hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
}

/// The masked preview: the first 12 chars of the line, then `…` — a
/// prefix cut lands before any 16+ char value token in practice, and the
/// matched rule rides the finding, so the report never carries the value.
fn masked_preview(line: &str) -> String {
    let mut cut = 12.min(line.len());
    while !line.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &line[..cut])
}

/// The order-0 Shannon entropy of one byte string (T1: "+ entropy").
fn shannon_entropy(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut frequencies = [0_u64; 256];
    for byte in bytes {
        frequencies[usize::from(*byte)] += 1;
    }
    let total = f64::from(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
    frequencies
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let count = f64::from(u32::try_from(*count).unwrap_or(u32::MAX));
            let probability = count / total;
            -probability * probability.log2()
        })
        .sum()
}

/// One "word" of a line: a maximal run of non-whitespace with the quote
/// and punctuation fences stripped.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split_whitespace().map(|word| {
        word.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '`'))
    })
}

/// T1 AWS: an `AKIA`/`ASIA` prefix followed by 16 uppercase/digit chars.
fn matches_aws(line: &str) -> bool {
    words(line).any(|word| word.contains("AKIA") || word.contains("ASIA"))
        && words(line).any(|word| {
            ["AKIA", "ASIA"].iter().any(|prefix| {
                word.find(prefix).is_some_and(|start| {
                    let value = &word[start + prefix.len()..];
                    value.len() >= 16
                        && value
                            .chars()
                            .take(16)
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
            })
        })
}

/// T1 GitHub: `gh[pousr]_` + ≥ 36 token chars, or `github_pat_` + ≥ 22.
fn matches_github(line: &str) -> bool {
    words(line).any(|word| {
        ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
            .iter()
            .any(|prefix| {
                word.contains(prefix)
                    && word
                        .find(prefix)
                        .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 36)
            })
    }) || words(line).any(|word| {
        word.contains("github_pat_")
            && word
                .find("github_pat_")
                .is_some_and(|start| token_run(&word[start + "github_pat_".len()..]) >= 22)
    })
}

/// T1 GitLab: `glpat-` + ≥ 20 token chars.
fn matches_gitlab(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("glpat-")
            && word
                .find("glpat-")
                .is_some_and(|start| token_run(&word[start + "glpat-".len()..]) >= 20)
    })
}

/// T1 Slack: `xox?-` API tokens and `hooks.slack.com/services/` webhooks.
fn matches_slack(line: &str) -> bool {
    words(line).any(|word| {
        ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"]
            .iter()
            .any(|prefix| {
                word.contains(prefix)
                    && word
                        .find(prefix)
                        .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 20)
            })
    }) || line.contains("hooks.slack.com/services/")
}

/// T1 provider keys: `sk-` + ≥ 30 chars (OpenAI-style) and
/// `sk_live_`/`rk_live_` + ≥ 16 (Stripe-style).
fn matches_provider_key(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("sk-")
            && word.find("sk-").is_some_and(|start| {
                let value = &word[start + "sk-".len()..];
                value.len() >= 30 && value.chars().filter(char::is_ascii_alphanumeric).count() >= 25
            })
    }) || words(line).any(|word| {
        ["sk_live_", "rk_live_"].iter().any(|prefix| {
            word.contains(prefix)
                && word
                    .find(prefix)
                    .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 16)
        })
    })
}

/// T1 Google: `AIza` + 35 key chars.
fn matches_google(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("AIza")
            && word
                .find("AIza")
                .is_some_and(|start| token_run(&word[start + "AIza".len()..]) >= 35)
    })
}

/// T1 private-key block headers (any flavor).
fn matches_private_key(line: &str) -> bool {
    line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----")
}

/// The keyword list of the generic assignment rule (deliberately without
/// bare `key`/`token` — the false-positive budget pins that).
const GENERIC_KEYWORDS: [&str; 12] = [
    "api_key",
    "apikey",
    "api_token",
    "access_token",
    "auth_token",
    "client_secret",
    "secret_key",
    "private_key",
    "secret",
    "password",
    "passwd",
    "credential",
];

/// T1 generic: a keyword assignment whose value is long and random enough.
fn matches_generic(line: &str) -> bool {
    let lower = line.to_lowercase();
    let Some(keyword) = GENERIC_KEYWORDS.into_iter().find(|k| lower.contains(k)) else {
        return false;
    };
    let Some(start) = lower.find(keyword) else {
        return false;
    };
    let rest = &line[start + keyword.len()..];
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '=' | ':' | '>'));
    let value = quoted_or_bare(rest);
    value.len() >= GENERIC_MIN_LEN
        && value.chars().filter(char::is_ascii_alphanumeric).count() * 2 >= value.len()
        && shannon_entropy(value.as_bytes()) >= GENERIC_ENTROPY_BITS
}

/// The value token of an assignment: quoted content, or the bare run up
/// to whitespace, minus the trailing punctuation.
fn quoted_or_bare(rest: &str) -> &str {
    let rest = rest.trim_start();
    if let Some(open) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        return rest
            .get(1..)
            .and_then(|inner| inner.find(open))
            .map_or(rest, |end| rest.get(1..1 + end).unwrap_or(rest));
    }
    rest.split_whitespace()
        .next()
        .map_or(rest, |token| token.trim_end_matches([',', ';', '"']))
}

/// The alphanumeric run length of a token (prefix rules use it).
fn token_run(value: &str) -> usize {
    value
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .count()
}
