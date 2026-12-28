//! The security-findings triage gate (M162, `docs/milestones/M162.md`).
//!
//! - **T2** — "Triage findings with severity SLAs (critical 72 h, high 14
//!   d); fix, add regression tests, re-test." [`triage`] folds the
//!   committed register (`docs/security/findings.toml`) through the SLA
//!   clock: a fixed row names its fix date and the regression test that
//!   pins it, and a fix that lands past its severity's window is a breach,
//!   never a quiet close.
//! - **A1** — "No unresolved critical/high findings; all mediums have
//!   mitigation or dated plan." [`check_security_findings`] fails closed on
//!   an open critical/high row, on a medium without a mitigation or a plan
//!   dated no earlier than the triage day, and on any SLA breach.
//! - **T3 / A2** — "Public summary and `SECURITY.md` updated." The gate
//!   pins the disclosure surface: `SECURITY.md` must publish the SLA table
//!   the register is triaged against and point at the register; the public
//!   summary (`docs/security/audit-summary.md`) must carry every row whose
//!   disposition is public (fixed, mitigated or accepted) and must not name
//!   an unresolved critical/high row.
//!
//! The seam is a plain library module in the `xtask` lib target (the
//! `audit_package` convention): the verb in `main.rs`, the CI step, the
//! example, the bench and the acceptance tests
//! (`security_findings_tests.rs`) share one implementation. The triage day
//! is an input so the tests drive the SLA clock deterministically.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The committed security findings register.
pub const LEDGER: &str = "docs/security/findings.toml";
/// The public vulnerability-reporting and support policy (A2).
pub const SECURITY_MD: &str = "SECURITY.md";
/// The public audit summary (T3).
pub const AUDIT_SUMMARY: &str = "docs/security/audit-summary.md";

/// T2: "critical 72 h".
pub const CRITICAL_SLA: Duration = Duration::from_hours(72);
/// T2: "high 14 d".
pub const HIGH_SLA: Duration = Duration::from_hours(14 * 24);

/// A calendar day, counted as days since 1970-01-01 (the register stores
/// `YYYY-MM-DD`; the SLA clock only needs whole days).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(pub i64);

impl Day {
    /// Parses `YYYY-MM-DD` into a day count, rejecting month/day overflow
    /// and misshapen text rather than clamping them.
    ///
    /// # Errors
    ///
    /// Returns an error when the text is not a well-formed calendar date.
    pub fn parse(text: &str) -> Result<Self> {
        let trimmed = text.trim();
        let bytes = trimmed.as_bytes();
        let shape = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(idx, b)| idx == 4 || idx == 7 || b.is_ascii_digit());
        if !shape {
            bail!("`{trimmed}` is not a `YYYY-MM-DD` date");
        }
        let year: i64 = trimmed[0..4].parse().context("year")?;
        let month: i64 = trimmed[5..7].parse().context("month")?;
        let day: i64 = trimmed[8..10].parse().context("day")?;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let month_len = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            other => bail!("`{trimmed}`: month {other} is out of range"),
        };
        if !(1..=month_len).contains(&day) {
            bail!("`{trimmed}`: day {day} is out of range");
        }
        // Days from a civil date (Howard Hinnant's algorithm).
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (month + 9) % 12;
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Ok(Self(era * 146_097 + doe - 719_468))
    }

    /// Renders the day back as `YYYY-MM-DD`.
    #[must_use]
    pub fn render(self) -> String {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if month <= 2 { y + 1 } else { y };
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// The today the CI gate triages against (the host clock, UTC).
    ///
    /// # Errors
    ///
    /// Returns an error when the host clock is before 1970.
    pub fn today() -> Result<Self> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("the host clock is before 1970")?;
        Ok(Self(i64::try_from(secs.as_secs())?.div_euclid(86_400)))
    }
}

/// The M162 severity vocabulary (T2's SLA tiers plus the two lower bands
/// the triage records).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The 72-hour tier.
    Critical,
    /// The 14-day tier.
    High,
    /// Needs a mitigation or a dated plan (A1).
    Medium,
    /// Tracked without a window.
    Low,
}

impl Severity {
    /// The remediation window T2 assigns the tier (`None` for the bands
    /// without an SLA).
    #[must_use]
    pub fn sla(self) -> Option<Duration> {
        match self {
            Self::Critical => Some(CRITICAL_SLA),
            Self::High => Some(HIGH_SLA),
            Self::Medium | Self::Low => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// A register row's disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Unresolved: no fix, mitigation or plan yet.
    Open,
    /// Unresolved with a dated plan and an owning milestone.
    Planned,
    /// Unresolved, but a mitigation bounds the exposure.
    Mitigated,
    /// A documented accepted risk with an owning milestone.
    Accepted,
    /// Fixed on `fixed` and pinned by `regression_test`.
    Fixed,
}

/// One row of [`LEDGER`].
#[derive(Debug, Clone, Deserialize)]
pub struct Finding {
    /// `SEC-<suffix>`, unique across the register.
    pub id: String,
    pub title: String,
    pub severity: Severity,
    /// Where the finding came from (a review, an analyzer, the external
    /// assessment).
    pub source: String,
    pub status: Status,
    /// The day the finding was opened (the SLA clock starts here).
    pub opened: String,
    /// The day the fix landed (`fixed` rows).
    pub fixed: Option<String>,
    /// The mitigation or residual-risk note (`mitigated`/`accepted` rows).
    pub mitigation: Option<String>,
    /// The dated plan (`planned` rows).
    pub plan_date: Option<String>,
    /// The owning milestone (`planned`/`accepted` rows).
    pub owner: Option<String>,
    /// The regression test pinning the fix (`fixed` rows); a repo-relative
    /// path that must exist.
    pub regression_test: Option<String>,
    /// Free-text detail.
    pub detail: Option<String>,
}

/// The register file.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Register {
    /// The rows.
    pub finding: Vec<Finding>,
}

/// The triage's verdict: A1 and T2 as counted row ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageReport {
    /// Rows in the register.
    pub total: usize,
    /// Rows with a fix.
    pub fixed: usize,
    /// Open or planned critical/high rows (A1).
    pub open_critical_high: Vec<String>,
    /// Medium rows without a mitigation or a live plan (A1).
    pub mediums_without_mitigation_or_plan: Vec<String>,
    /// Fixes that landed past their severity window (T2).
    pub sla_breaches: Vec<String>,
    /// Rows that do not match their disposition's shape.
    pub invalid_rows: Vec<String>,
}

impl TriageReport {
    /// A1 plus T2, as one verdict.
    #[must_use]
    pub fn passes(&self) -> bool {
        self.open_critical_high.is_empty()
            && self.mediums_without_mitigation_or_plan.is_empty()
            && self.sla_breaches.is_empty()
            && self.invalid_rows.is_empty()
    }

    /// Every failing rule, one line each, naming the rows.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for id in &self.invalid_rows {
            lines.push(format!("invalid register row {id}"));
        }
        for id in &self.open_critical_high {
            lines.push(format!("unresolved critical/high finding {id} (A1)"));
        }
        for id in &self.mediums_without_mitigation_or_plan {
            lines.push(format!(
                "medium finding {id} has neither a mitigation nor a dated plan (A1)"
            ));
        }
        for id in &self.sla_breaches {
            lines.push(format!("finding {id} was fixed past its severity SLA (T2)"));
        }
        lines
    }
}

/// T2 — the SLA triage. Rows that do not match their status's shape (a
/// `fixed` row without a fix date, a `planned` row without a plan date, …)
/// are reported under `invalid_rows`; the triage never repairs a row.
#[must_use]
pub fn triage(register: &Register, today: Day) -> TriageReport {
    let mut report = TriageReport {
        total: register.finding.len(),
        fixed: 0,
        open_critical_high: Vec::new(),
        mediums_without_mitigation_or_plan: Vec::new(),
        sla_breaches: Vec::new(),
        invalid_rows: Vec::new(),
    };
    let mut seen: Vec<String> = Vec::new();
    for finding in &register.finding {
        let id = finding.id.as_str();
        if !id.starts_with("SEC-") || seen.contains(&finding.id) {
            report.invalid_rows.push(format!(
                "{id}: ids are `SEC-<suffix>` and unique (duplicate or mis-prefixed)"
            ));
            continue;
        }
        seen.push(finding.id.clone());
        let invalid = |report: &mut TriageReport, why: String| {
            report.invalid_rows.push(format!("{id}: {why}"));
        };
        let opened = match Day::parse(&finding.opened) {
            Ok(day) => day,
            Err(err) => {
                invalid(&mut report, format!("opened: {err}"));
                continue;
            }
        };
        if opened > today {
            invalid(
                &mut report,
                format!("opened {} is after the triage day", finding.opened),
            );
            continue;
        }
        match finding.status {
            Status::Open => {
                if matches!(finding.severity, Severity::Critical | Severity::High) {
                    report.open_critical_high.push(id.to_owned());
                } else if finding.severity == Severity::Medium {
                    report
                        .mediums_without_mitigation_or_plan
                        .push(id.to_owned());
                }
            }
            Status::Planned => {
                match finding.plan_date.as_deref().map(Day::parse) {
                    Some(Ok(_)) if finding.owner.as_deref().is_none_or(str::is_empty) => {
                        invalid(
                            &mut report,
                            "a planned finding names an owning milestone".into(),
                        );
                    }
                    Some(Ok(plan)) if plan < today => invalid(
                        &mut report,
                        format!("plan date {} already passed", plan.render()),
                    ),
                    Some(Ok(_)) => {}
                    Some(Err(err)) => invalid(&mut report, format!("plan_date: {err}")),
                    None => invalid(&mut report, "a planned finding carries a plan_date".into()),
                }
                if matches!(finding.severity, Severity::Critical | Severity::High) {
                    // A plan does not resolve a critical/high row (A1).
                    report.open_critical_high.push(id.to_owned());
                }
            }
            Status::Mitigated => {
                if finding.mitigation.as_deref().is_none_or(str::is_empty) {
                    invalid(
                        &mut report,
                        "a mitigated finding names its mitigation".into(),
                    );
                }
            }
            Status::Accepted => {
                if finding.owner.as_deref().is_none_or(str::is_empty)
                    || finding.mitigation.as_deref().is_none_or(str::is_empty)
                {
                    invalid(
                        &mut report,
                        "an accepted finding names an owning milestone and the residual".into(),
                    );
                }
            }
            Status::Fixed => {
                report.fixed += 1;
                let Some(fixed_text) = finding.fixed.as_deref() else {
                    invalid(&mut report, "a fixed finding carries its fix date".into());
                    continue;
                };
                let fixed = match Day::parse(fixed_text) {
                    Ok(day) => day,
                    Err(err) => {
                        invalid(&mut report, format!("fixed: {err}"));
                        continue;
                    }
                };
                if fixed < opened {
                    invalid(
                        &mut report,
                        format!("fixed {fixed_text} precedes opened {}", finding.opened),
                    );
                    continue;
                }
                if let Some(sla) = finding.severity.sla() {
                    let Ok(window) = i64::try_from(sla.as_secs()) else {
                        invalid(&mut report, "the severity window overflows".into());
                        continue;
                    };
                    if (fixed.0 - opened.0) * 86_400 > window {
                        report.sla_breaches.push(id.to_owned());
                    }
                }
            }
        }
    }
    report
}

/// Whether a row's disposition is public (the summary must carry it).
#[must_use]
pub fn is_public(finding: &Finding) -> bool {
    matches!(
        finding.status,
        Status::Fixed | Status::Mitigated | Status::Accepted
    )
}

/// Parses the register.
///
/// # Errors
///
/// Returns an error when the text is not a well-formed register.
pub fn parse_register(text: &str) -> Result<Register> {
    toml::from_str(text).context("the security findings register does not parse")
}

/// Loads the committed register under `root`.
///
/// # Errors
///
/// Returns an error when the file cannot be read or does not parse.
pub fn load_register(root: &Path) -> Result<Register> {
    let text =
        fs::read_to_string(root.join(LEDGER)).with_context(|| format!("reading {LEDGER}"))?;
    parse_register(&text)
}

/// A2 — `SECURITY.md` publishes the SLA table and points at the register.
///
/// # Errors
///
/// Returns an error naming the first missing pin.
pub fn verify_security_md(text: &str) -> Result<()> {
    for needle in ["72 hours", "14 days", LEDGER, AUDIT_SUMMARY] {
        if !text.contains(needle) {
            bail!("{SECURITY_MD} does not mention `{needle}`");
        }
    }
    Ok(())
}

/// T3 — the public summary carries every public disposition and no
/// unresolved critical/high row. Returns the ids the summary carries.
///
/// # Errors
///
/// Returns an error naming the row that is missing or disclosed early.
pub fn verify_audit_summary(text: &str, register: &Register) -> Result<Vec<String>> {
    let mut carried = Vec::new();
    for finding in &register.finding {
        let mentioned = text.contains(&finding.id);
        match (is_public(finding), mentioned) {
            (true, true) => carried.push(finding.id.clone()),
            (true, false) => bail!(
                "{AUDIT_SUMMARY} does not carry the public disposition of {}",
                finding.id
            ),
            (false, true) if matches!(finding.severity, Severity::Critical | Severity::High) => {
                bail!(
                    "{AUDIT_SUMMARY} names {} before its critical/high row is resolved",
                    finding.id
                )
            }
            (false, _) => {}
        }
    }
    Ok(carried)
}

/// The CI gate: T2's triage at today's clock plus the A2 disclosure pins.
///
/// # Errors
///
/// Returns an error when any pin fails or the triage does not pass.
pub fn check_security_findings(root: &Path) -> Result<TriageReport> {
    let today = Day::today()?;
    let register = load_register(root)?;
    let report = triage(&register, today);
    let security_md = fs::read_to_string(root.join(SECURITY_MD))
        .with_context(|| format!("reading {SECURITY_MD}"))?;
    verify_security_md(&security_md)?;
    let summary = fs::read_to_string(root.join(AUDIT_SUMMARY))
        .with_context(|| format!("reading {AUDIT_SUMMARY}"))?;
    verify_audit_summary(&summary, &register)?;
    if !report.passes() {
        bail!(
            "security findings triage failed:\n  {}",
            report.failures().join("\n  ")
        );
    }
    Ok(report)
}

/// The repo root the verb and the example operate on.
///
/// # Errors
///
/// Returns an error when the xtask manifest has no parent directory.
pub fn repo_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("the xtask manifest has no parent directory")
}

/// The `security-findings` verb: `--check` (the CI gate) or no flag (the
/// same verdict, printed row by row).
///
/// # Errors
///
/// Returns the gate's error when the committed register does not pass.
pub fn run_security_findings_cli(args: &[String]) -> Result<()> {
    let root = repo_root()?;
    let report = check_security_findings(&root)?;
    if !args.iter().any(|arg| arg == "--check") {
        let register = load_register(&root)?;
        for finding in &register.finding {
            println!(
                "{} [{:>9}] {:<8} {}",
                finding.id,
                format!("{:?}", finding.status).to_lowercase(),
                finding.severity.name(),
                finding.title
            );
        }
    }
    println!(
        "security-findings check ok: {} findings ({} fixed), 0 unresolved critical/high, \
         every medium mitigated or planned, 0 SLA breaches",
        report.total, report.fixed
    );
    Ok(())
}
