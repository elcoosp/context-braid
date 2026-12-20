//! The M194 renderers (`docs/milestones/M194.md` T2): the standup
//! report's three output formats — Markdown (the clipboard path), a
//! Slack-style digest and a release-notes draft — plus the T1 on-device
//! phrasing hook (M188).
//!
//! > **T2.** Output formats: Markdown/clipboard, Slack-style, release
//! > notes draft.
//!
//! The renderers are pure functions of `(report, copy)` (A2: byte-
//! identical output for identical input; no clock, no environment). The
//! model crate stays free of the i18n machinery: the shipped surfaces
//! (the `braid standup` CLI verb) build [`StandupCopy`] from their own
//! localized catalogs (INV-07); [`StandupCopy::english`] exists for the
//! model tests, benches and examples only.

use crate::standup::{StandupReport, StandupSection, StandupWorkItem, WorkKind};
use std::fmt::Write as _;

/// The output format (T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandupFormat {
    /// GitHub-flavored Markdown (the clipboard path).
    Markdown,
    /// The Slack-style digest (`*bold*`, `•` bullets).
    Slack,
    /// The release-notes draft (shipped work only, no session roster).
    ReleaseNotes,
}

/// The localized frame copy the renderer interpolates (INV-07: no
/// hard-coded language in user-visible strings — shipped surfaces fill
/// this from their catalogs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandupCopy {
    /// The report title ("Standup").
    pub title: String,
    /// The sessions roster label.
    pub sessions: String,
    /// The work label (the totals footer).
    pub work: String,
    /// The commits count label (the totals footer).
    pub commits: String,
    /// The pull-requests count label (the totals footer).
    pub pulls: String,
    /// The ungrouped "general work" bucket heading.
    pub other: String,
    /// The empty-window line.
    pub empty: String,
    /// The release-notes draft heading.
    pub release_notes: String,
}

impl StandupCopy {
    /// The English frame copy for the model tests, benches and examples.
    /// Shipped surfaces must localize through their own catalogs (INV-07).
    #[must_use]
    pub fn english() -> Self {
        Self {
            title: "Standup".to_string(),
            sessions: "Sessions".to_string(),
            work: "Work".to_string(),
            commits: "commits".to_string(),
            pulls: "pull requests".to_string(),
            other: "General work".to_string(),
            empty: "No activity in this window.".to_string(),
            release_notes: "Release notes draft".to_string(),
        }
    }
}

/// The optional on-device phrasing hook (T1, the M188 seam — the
/// `SubjectRefiner` convention): a local model may rephrase one
/// repository section's lead line. `None` keeps the deterministic
/// default; the hook runs fully offline by contract (A2).
pub trait StandupPhraser {
    /// The section's lead line, or `None` to keep the default rendering.
    fn phrase(&self, section: &StandupSection) -> Option<String>;
}

/// Renders the report in `format` (T2) with the default phrasing.
#[must_use]
pub fn render(report: &StandupReport, format: StandupFormat, copy: &StandupCopy) -> String {
    render_with_phraser(report, format, copy, None)
}

/// Renders the report in `format` (T2) with an optional M188 phraser.
#[must_use]
pub fn render_with_phraser(
    report: &StandupReport,
    format: StandupFormat,
    copy: &StandupCopy,
    phraser: Option<&dyn StandupPhraser>,
) -> String {
    let date = day_label(report.since_ms);
    match format {
        StandupFormat::Markdown => render_markdown(report, copy, &date, phraser),
        StandupFormat::Slack => render_slack(report, copy, &date),
        StandupFormat::ReleaseNotes => render_release_notes(report, copy),
    }
}

/// The `YYYY-MM-DD` label of an epoch-ms instant (UTC; the M16 calendar
/// math). `String`'s `fmt::Write` cannot fail, so the `let _ =` shape is
/// the M29 convention rather than an ignored error.
fn day_label(ms: u64) -> String {
    let days = i64::try_from(ms).unwrap_or(0).div_euclid(86_400_000);
    let (year, month, day) = crate::standup::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The totals footer shared by the Markdown and Slack renderers.
fn totals_line(report: &StandupReport, copy: &StandupCopy) -> String {
    let totals = &report.totals;
    format!(
        "{}: {} ({} {}, {} {}) — {}: {}",
        copy.work,
        totals.work_items,
        totals.commits,
        copy.commits,
        totals.pulls,
        copy.pulls,
        copy.sessions,
        totals.sessions
    )
}

/// One work item's bullet (the `(PR)` marker separates the shapes).
fn work_bullet(item: &StandupWorkItem) -> String {
    let marker = match item.kind {
        WorkKind::Commit => String::new(),
        WorkKind::PullRequest => " (PR)".to_string(),
    };
    if item.platform.is_empty() {
        format!("- {}{}", item.subject, marker)
    } else {
        format!("- {}{} — {}", item.subject, marker, item.platform)
    }
}

/// T2's Markdown rendering (the clipboard path).
fn render_markdown(
    report: &StandupReport,
    copy: &StandupCopy,
    date: &str,
    phraser: Option<&dyn StandupPhraser>,
) -> String {
    let mut out = String::new();
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "# {} — {}", copy.title, date);
    if report.sections.is_empty() && report.sessions.is_empty() {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out);
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "{}", copy.empty);
        return out;
    }
    for section in &report.sections {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out);
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "## {}", section.repo);
        if let Some(lead) = phraser.and_then(|phraser| phraser.phrase(section)) {
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = writeln!(out);
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = writeln!(out, "{lead}");
        }
        for group in &section.issue_groups {
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = writeln!(out);
            let heading = group.issue.clone().unwrap_or_else(|| copy.other.clone());
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = writeln!(out, "### {heading}");
            for item in &group.items {
                // `String`'s `Write` impl cannot fail (M29 T2)
                let _ = writeln!(out, "{}", work_bullet(item));
            }
        }
    }
    if !report.sessions.is_empty() {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out);
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "## {}", copy.sessions);
        for session in &report.sessions {
            let title = session
                .title
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = write!(out, "- {title}");
            if let Some(note) = &session.note {
                // `String`'s `Write` impl cannot fail (M29 T2)
                let _ = write!(out, " — _{note}_");
            }
            // `String`'s `Write` impl cannot fail (M29 T2)
            let _ = writeln!(out, " ({})", session.agent_id);
        }
    }
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out);
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "---");
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "{}", totals_line(report, copy));
    out
}

/// T2's Slack-style rendering.
fn render_slack(report: &StandupReport, copy: &StandupCopy, date: &str) -> String {
    let mut out = String::new();
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "*{} — {}*", copy.title, date);
    if report.sections.is_empty() && report.sessions.is_empty() {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "{}", copy.empty);
        return out;
    }
    for section in &report.sections {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "*{}*", section.repo);
        for group in &section.issue_groups {
            let heading = group.issue.clone().unwrap_or_else(|| copy.other.clone());
            for item in &group.items {
                let marker = match item.kind {
                    WorkKind::Commit => String::new(),
                    WorkKind::PullRequest => " (PR)".to_string(),
                };
                if item.platform.is_empty() {
                    // `String`'s `Write` impl cannot fail (M29 T2)
                    let _ = writeln!(out, "• [{}] {}{}", heading, item.subject, marker);
                } else {
                    // `String`'s `Write` impl cannot fail (M29 T2)
                    let _ = writeln!(
                        out,
                        "• [{}] {}{} — _{}_",
                        heading, item.subject, marker, item.platform
                    );
                }
            }
        }
    }
    if !report.sessions.is_empty() {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "*{}*", copy.sessions);
        for session in &report.sessions {
            let title = session
                .title
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            if let Some(note) = &session.note {
                // `String`'s `Write` impl cannot fail (M29 T2)
                let _ = writeln!(out, "• {title} — _{note}_ ({})", session.agent_id);
            } else {
                // `String`'s `Write` impl cannot fail (M29 T2)
                let _ = writeln!(out, "• {title} ({})", session.agent_id);
            }
        }
    }
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "{}", totals_line(report, copy));
    out
}

/// T2's release-notes draft: the shipped work only (no session roster),
/// one section per repository.
fn render_release_notes(report: &StandupReport, copy: &StandupCopy) -> String {
    let mut out = String::new();
    // `String`'s `Write` impl cannot fail (M29 T2)
    let _ = writeln!(out, "## {}", copy.release_notes);
    if report.sections.is_empty() {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out);
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "{}", copy.empty);
        return out;
    }
    for section in &report.sections {
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out);
        // `String`'s `Write` impl cannot fail (M29 T2)
        let _ = writeln!(out, "### {}", section.repo);
        for group in &section.issue_groups {
            for item in &group.items {
                let marker = match item.kind {
                    WorkKind::Commit => String::new(),
                    WorkKind::PullRequest => " (PR)".to_string(),
                };
                // `String`'s `Write` impl cannot fail (M29 T2)
                let _ = writeln!(out, "- {}{}", item.subject, marker);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standup::{StandupInput, StandupWindow, WorkKind};

    #[test]
    fn day_label_pins_the_known_calendar() {
        assert_eq!(day_label(0), "1970-01-01");
        // 2026-01-08 is epoch day 20 461.
        assert_eq!(day_label(20_461 * 86_400_000), "2026-01-08");
    }

    #[test]
    fn an_empty_report_renders_the_empty_line() {
        let report = crate::standup::build_report(&StandupInput {
            window: StandupWindow::Day,
            now_ms: 0,
            sessions: Vec::new(),
            work: Vec::new(),
        });
        let copy = StandupCopy::english();
        let markdown = render(&report, StandupFormat::Markdown, &copy);
        assert!(markdown.starts_with("# Standup — 1970-01-01"));
        assert!(markdown.contains("No activity in this window."));
        let slack = render(&report, StandupFormat::Slack, &copy);
        assert!(slack.contains("No activity in this window."));
        let notes = render(&report, StandupFormat::ReleaseNotes, &copy);
        assert!(notes.contains("No activity in this window."));
    }

    #[test]
    fn human_work_omits_the_platform_marker() {
        let report = crate::standup::build_report(&StandupInput {
            window: StandupWindow::Day,
            now_ms: 86_400_000,
            sessions: Vec::new(),
            work: vec![crate::standup::StandupWorkItem {
                repo: "/repos/web".to_string(),
                kind: WorkKind::Commit,
                subject: "Update the README".to_string(),
                platform: String::new(),
                session_id: String::new(),
                at_ms: 86_400_000,
            }],
        });
        let markdown = render(&report, StandupFormat::Markdown, &StandupCopy::english());
        assert!(markdown.contains("- Update the README\n"));
        assert!(!markdown.contains(" —  "));
    }
}
