//! Crash reports (M18 T1, `docs/milestones/M18.md`): redacted, atomic,
//! retention-capped report files under the private log directory
//! (`…/ContextBraid/crashes/`), plus the safe-mode marker the doctor check
//! reads.
//!
//! Redaction contract (A3 — "No crash report contains secrets"):
//! - the M15 URL scan runs over every embedded text (query/path hash);
//! - **stronger than the log pipeline**: URL userinfo (`user:pass@`) is
//!   dropped and credential-shaped material (`ghp_…`, `github_pat_…`,
//!   `sk-…`, `token=/password=/secret=…` assignments) is replaced by a
//!   stable hash — a panic message is untrusted content (INV-11: data,
//!   never instructions, and never stored raw);
//! - the embedded log tail reuses the M15 [`last_redacted_lines`] contract.
//!
//! Reports are local-only artifacts (INV-08): nothing uploads them; the
//! optional `braid crash share` command prints a prefilled issue link the
//! user explicitly copies (T3 — never automatic).

use crate::logging::redact::{Redactor, hash8};
use anyhow::{Context, Result};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Where and how crash reports are written for one daemon installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReportConfig {
    /// The report directory (`…/ContextBraid/crashes`, 0700).
    pub report_dir: PathBuf,
    /// The M15 rotating-log directory (source of the redacted tail).
    pub log_dir: PathBuf,
    /// The reporting component (`braidd`).
    pub component: String,
    /// The daemon version embedded in every report.
    pub version: String,
    /// Retention cap (INV-13): at most this many reports, oldest pruned.
    pub max_reports: usize,
}

/// One crash report's inputs (M18 T1: backtrace, version, last 200 log
/// lines — the version comes from the config).
#[derive(Debug, Clone)]
pub struct CrashReportParams<'a> {
    /// Report kind: `panic` (hook), `actor_error` (supervisor).
    pub kind: &'a str,
    /// The panicking/crashing thread, when known.
    pub thread: Option<&'a str>,
    /// The panic/error message (redacted before storage).
    pub message: &'a str,
    /// The captured backtrace (paths are local-only diagnosis aids).
    pub backtrace: Option<&'a str>,
    /// Wall-clock epoch ms of the crash.
    pub now_ms: i64,
}

/// The safe-mode marker file (M18 T2: doctor input across restarts).
#[must_use]
pub fn marker_path(report_dir: &Path) -> PathBuf {
    report_dir.join("SAFE_MODE")
}

/// Writes the safe-mode marker (best-effort: a failed write is logged by the
/// caller through the returned error).
///
/// # Errors
///
/// Returns an error when the directory cannot be created or the marker file
/// cannot be written.
pub fn write_marker(report_dir: &Path) -> Result<()> {
    fs::create_dir_all(report_dir).context("creating the crash report directory")?;
    fs::write(
        marker_path(report_dir),
        "safe mode: no sensors, minimal IPC\n",
    )
    .context("writing the safe-mode marker")
}

/// Removes the safe-mode marker (operator reset path). No-op when absent.
pub fn clear_marker(report_dir: &Path) {
    let _ = fs::remove_file(marker_path(report_dir));
}

/// Applies the crash-report redaction contract to one free-text section
/// (M18 A3): M15 URL scan, userinfo drop, credential-pattern scrub.
#[must_use]
pub fn scrub_text(text: &str) -> String {
    let url_scanned = Redactor::new(true, false).redact_str(text);
    scrub_credentials(&drop_url_userinfo(&url_scanned))
}

/// Drops `user:password@` userinfo from any remaining `scheme://…` URL
/// (the M15 scan keeps the authority; reports must not keep credentials).
fn drop_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let after_scheme = at + 3;
        out.push_str(&rest[..after_scheme]);
        let authority_end = rest[after_scheme..]
            .find(['/', '?', '#', ' ', '"', '\''])
            .map_or(rest.len(), |offset| after_scheme + offset);
        let authority = &rest[after_scheme..authority_end];
        match authority.rfind('@') {
            // Keep only the host part after the last `@`.
            Some(at_sign) => out.push_str(&authority[at_sign + 1..]),
            None => out.push_str(authority),
        }
        rest = &rest[authority_end..];
    }
    out.push_str(rest);
    out
}

/// Credential-shaped material that must never survive into a report (M18
/// A3): provider token prefixes and `key=value` assignments carrying
/// secrets. Replaced by a stable `#s{hash}` so correlation stays possible
/// without leaking the value.
fn scrub_credentials(text: &str) -> String {
    const TOKEN_PREFIXES: [&str; 7] =
        ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "sk-"];
    const SECRET_KEYS: [&str; 5] = ["token=", "password=", "secret=", "api_key=", "apikey="];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for prefix in TOKEN_PREFIXES {
            if let Some(at) = rest.find(prefix) {
                let value_start = at + prefix.len();
                let value_end = rest[value_start..]
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                    .map_or(rest.len(), |offset| value_start + offset);
                if value_end > value_start {
                    let value = &rest[at..value_end];
                    out.push_str(&rest[..at]);
                    let _ = write!(out, "#s{}", hash8(value));
                    rest = &rest[value_end..];
                    continue 'outer;
                }
            }
        }
        for key in SECRET_KEYS {
            let lower = rest.to_ascii_lowercase();
            if let Some(at) = lower.find(key) {
                let value_start = at + key.len();
                let value_end = rest[value_start..]
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ';')
                    .map_or(rest.len(), |offset| value_start + offset);
                if value_end > value_start {
                    let value = &rest[value_start..value_end];
                    if !value.is_empty() {
                        out.push_str(&rest[..value_start]);
                        let _ = write!(out, "#s{}", hash8(value));
                        rest = &rest[value_end..];
                        continue 'outer;
                    }
                }
            }
        }
        // No credential pattern at the front — emit one character and scan on.
        let next = rest
            .char_indices()
            .nth(1)
            .map_or(rest.len(), |(offset, _)| offset);
        let (chunk, tail) = rest.split_at(next);
        out.push_str(chunk);
        rest = tail;
    }
    out
}

/// Writes one crash report atomically (`.part` → rename), embedding the
/// redacted message, the backtrace and the last 200 redacted log lines, and
/// prunes the retention cap (M18 T1, INV-13).
///
/// # Errors
///
/// Returns an error when the report directory cannot be prepared or the
/// write/rename fails; the panic hook degrades to `stderr` in that case.
pub fn write_report(config: &CrashReportConfig, params: &CrashReportParams) -> Result<PathBuf> {
    fs::create_dir_all(&config.report_dir).context("creating the crash report directory")?;
    // 0700 like every private ContextBraid directory (INV-10).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&config.report_dir, fs::Permissions::from_mode(0o700));
    }
    let file_name = format!(
        "crash-{}-{}-{}.log",
        params.now_ms,
        std::process::id(),
        hash8(&format!("{}|{}", params.kind, params.message))
    );
    let path = config.report_dir.join(&file_name);
    let part = config.report_dir.join(format!("{file_name}.part"));

    let mut body = String::new();
    let _ = writeln!(body, "ContextBraid crash report ({})", config.component);
    let _ = writeln!(body, "version: {}", config.version);
    let _ = writeln!(body, "at_ms: {}", params.now_ms);
    let _ = writeln!(body, "kind: {}", params.kind);
    if let Some(thread) = params.thread {
        let _ = writeln!(body, "thread: {thread}");
    }
    body.push_str("\n== panic (redacted) ==\n");
    body.push_str(&scrub_text(params.message));
    body.push('\n');
    if let Some(backtrace) = params.backtrace {
        body.push_str("\n== backtrace ==\n");
        body.push_str(backtrace);
        body.push('\n');
    }
    body.push_str("\n== last 200 log lines (redacted) ==\n");
    match crate::logging::last_redacted_lines(&config.log_dir, 200) {
        Ok(lines) => {
            for line in lines {
                // The rendered lines left the JSON envelope, so the M18
                // scrubber (URL userinfo + credentials) runs over each one
                // on top of the M15 redaction contract (M18 A3).
                body.push_str(&scrub_text(&line));
                body.push('\n');
            }
        }
        Err(err) => {
            let _ = writeln!(body, "<log tail unavailable: {err:#}>");
        }
    }

    fs::write(&part, body).context("writing the crash report part file")?;
    fs::rename(&part, &path).context("publishing the crash report")?;
    prune_reports(config)?;
    Ok(path)
}

/// Retention (INV-13): keeps at most `max_reports` reports, deleting the
/// oldest by embedded timestamp.
fn prune_reports(config: &CrashReportConfig) -> Result<()> {
    let mut reports = list_reports(&config.report_dir)?;
    while reports.len() > config.max_reports
        && let Some(oldest) = reports.pop()
    {
        let _ = fs::remove_file(&oldest);
    }
    Ok(())
}

/// Lists the report files, newest first (the `braid crash list` surface).
///
/// # Errors
///
/// Returns an error when the directory exists but cannot be read.
pub fn list_reports(report_dir: &Path) -> Result<Vec<PathBuf>> {
    if !report_dir.exists() {
        return Ok(Vec::new());
    }
    let mut reports: Vec<(String, PathBuf)> = fs::read_dir(report_dir)
        .with_context(|| format!("reading {}", report_dir.display()))?
        .filter_map(std::result::Result::ok)
        .filter(|entry| {
            entry.path().extension().is_some_and(|ext| ext == "log")
                && entry.file_name().to_string_lossy().starts_with("crash-")
        })
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .collect();
    // Newest first: the embedded epoch-ms sorts the crash-<ts>-… names.
    reports.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(reports.into_iter().map(|(_, path)| path).collect())
}

/// Counts the reports stamped within the last `window_ms` before `now_ms`
/// (the crash-loop bootstrap input).
///
/// # Errors
///
/// Returns an error when the report directory exists but cannot be read.
pub fn count_recent_reports(report_dir: &Path, window_ms: i64, now_ms: i64) -> Result<usize> {
    let cutoff = now_ms.saturating_sub(window_ms);
    let mut recent = 0_usize;
    for path in list_reports(report_dir)? {
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let Some(stamp_text) = name
            .strip_prefix("crash-")
            .and_then(|rest| rest.split('-').next().map(str::to_owned))
        else {
            continue;
        };
        if let Ok(stamp) = stamp_text.parse::<i64>()
            && stamp >= cutoff
            && stamp <= now_ms
        {
            recent += 1;
        }
    }
    Ok(recent)
}

/// The prefilled, explicit GitHub-issue link for T3 (`braid crash share`):
/// the user copies the report themselves — nothing is uploaded.
#[must_use]
pub fn prefill_issue_url(version: &str, report_name: &str) -> String {
    let title = format!("Crash report ({version})");
    let body = format!(
        "ContextBraid {version} crashed. The report `{report_name}` is stored locally under \
         ~/Library/Logs/ContextBraid/crashes — please review it for secrets, then attach it \
         explicitly.\n\nSteps to reproduce:\n1. \n"
    );
    format!(
        "https://github.com/elcoosp/context-braid/issues/new?title={}&body={}",
        urlencode(&title),
        urlencode(&body)
    )
}

/// Minimal percent-encoding for query values (space, `&`, `=`, `?`, `#`).
fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        CrashReportConfig, CrashReportParams, count_recent_reports, drop_url_userinfo,
        list_reports, marker_path, scrub_credentials, scrub_text, write_report,
    };
    use std::fs;
    use std::path::PathBuf;

    fn config(root: &std::path::Path) -> CrashReportConfig {
        CrashReportConfig {
            report_dir: root.join("crashes"),
            log_dir: root.join("logs"),
            component: "braidd".to_string(),
            version: "0.2.0".to_string(),
            max_reports: 3,
        }
    }

    /// The userinfo drop keeps hosts but never credentials.
    #[test]
    fn url_userinfo_is_dropped_but_hosts_survive() {
        let scrubbed = drop_url_userinfo("sync https://user:hunter2@github.com/x failed");
        assert!(!scrubbed.contains("hunter2"), "{scrubbed}");
        assert!(scrubbed.contains("github.com"), "{scrubbed}");
    }

    /// Credential patterns are hashed, not dropped silently.
    #[test]
    fn credential_patterns_are_hashed() {
        let scrubbed = scrub_credentials("auth ghp_ABCDEF123456 then token=hunter2 end");
        assert!(!scrubbed.contains("ghp_ABCDEF123456"), "{scrubbed}");
        assert!(!scrubbed.contains("hunter2"), "{scrubbed}");
        assert!(scrubbed.contains("#s"), "{scrubbed}");
        assert!(scrub_credentials("nothing here").contains("nothing here"));
    }

    /// The full scrub stack handles the composed case (M18 A3 surface).
    #[test]
    fn scrub_text_handles_url_userinfo_and_tokens() {
        let scrubbed = scrub_text("panic https://user:hunter2@github.com/x?token=ghp_ABCDEF123456");
        assert!(!scrubbed.contains("hunter2"));
        assert!(!scrubbed.contains("ghp_ABCDEF123456"));
        assert!(scrubbed.contains("github.com"));
    }

    /// Reports are written atomically, listed newest first, and pruned to
    /// the retention cap (INV-13).
    #[test]
    fn reports_are_written_listed_and_pruned() -> anyhow::Result<()> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let root: PathBuf =
            std::env::temp_dir().join(format!("braid-m18-report-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let config = config(&root);
        for index in 0..5 {
            write_report(
                &config,
                &CrashReportParams {
                    kind: "panic",
                    thread: None,
                    message: "retention test",
                    backtrace: None,
                    now_ms: 1_796_371_200_000 + i64::from(index),
                },
            )?;
        }
        let reports = list_reports(&config.report_dir)?;
        assert_eq!(reports.len(), config.max_reports, "pruned to the cap");
        // Newest first: the highest embedded stamp leads.
        let newest = reports[0]
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        assert!(newest.contains("1796371200004"), "{newest}");
        // After pruning, the kept stamps are …002–…004: a 1 000 ms window
        // ending at …004 counts all three, and a 1 ms window keeps the last
        // two (…003 >= …004 - 1).
        assert_eq!(
            count_recent_reports(&config.report_dir, 1_000, 1_796_371_200_004)?,
            3
        );
        assert_eq!(
            count_recent_reports(&config.report_dir, 1, 1_796_371_200_004)?,
            2
        );
        Ok(())
    }

    /// The marker helpers round-trip (safe-mode doctor input).
    #[test]
    fn safe_mode_marker_round_trips() -> anyhow::Result<()> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let root: PathBuf =
            std::env::temp_dir().join(format!("braid-m18-marker-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let report_dir = root.join("crashes");
        super::write_marker(&report_dir)?;
        assert!(marker_path(&report_dir).exists());
        super::clear_marker(&report_dir);
        assert!(!marker_path(&report_dir).exists());
        Ok(())
    }
}
